//! Engine: usage store (plan palette-7 U3, U11; eval section 6.4). Frecency per
//! `"<mode>\x1f<item>"` key (`[score, last_day]`, day = days since the epoch) plus the pins, in
//! `$XDG_STATE_HOME/magic/palette/usage.json`. On choose `score = score × 0.5^(Δdays/14) + 1`;
//! at most [`CAP`] keys (the lowest decayed score is evicted). Written atomically (0600) on hide,
//! only when something changed.

use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// File name under the palette state dir.
pub const FILE: &str = "usage.json";
/// Keys kept.
pub const CAP: usize = 2000;
/// Days for a score to halve.
pub const HALF_LIFE_DAYS: f64 = 14.0;
/// Separator between mode id and item id in a key.
pub const SEP: char = '\u{1f}';

/// One pinned row: replayed like a chosen item of `mode` (`url` set = opened by the host).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pin {
    pub mode: String,
    pub item: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// `usage.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    pub v: u32,
    #[serde(default)]
    pub items: HashMap<String, (f64, u32)>,
    #[serde(default)]
    pub pins: Vec<Pin>,
    /// Key → `confirm` text of items that asked first when chosen, so a pin, a Recent or an
    /// item alias rebuilt from stored data still asks.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub asks: BTreeMap<String, String>,
}

impl Default for Usage {
    fn default() -> Self {
        Usage {
            v: 1,
            items: HashMap::new(),
            pins: Vec::new(),
            asks: BTreeMap::new(),
        }
    }
}

/// `"<mode>\x1f<item>"`.
pub fn key(mode: &str, item: &str) -> String {
    format!("{mode}{SEP}{item}")
}

/// Days since the Unix epoch, now.
pub fn today() -> u32 {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    (secs / 86_400) as u32
}

/// `score` recorded on `last` as seen on `now`.
pub fn decay(score: f64, last: u32, now: u32) -> f64 {
    let dt = now.saturating_sub(last) as f64;
    score * 0.5f64.powf(dt / HALF_LIFE_DAYS)
}

impl Usage {
    /// Decayed score of `key` on `now` (0 = never chosen).
    pub fn decayed(&self, key: &str, now: u32) -> f64 {
        self.items
            .get(key)
            .map(|&(s, d)| decay(s, d, now))
            .unwrap_or(0.0)
    }

    /// One choice of `key` on `now`; evicts the lowest decayed key beyond [`CAP`].
    pub fn bump(&mut self, key: &str, now: u32) {
        let s = self.decayed(key, now) + 1.0;
        self.items.insert(key.to_string(), (s, now));
        if self.items.len() > CAP {
            let low = self
                .items
                .iter()
                .filter(|(k, _)| k.as_str() != key)
                .min_by(|a, b| {
                    decay(a.1.0, a.1.1, now)
                        .total_cmp(&decay(b.1.0, b.1.1, now))
                        .then_with(|| b.0.cmp(a.0))
                })
                .map(|(k, _)| k.clone());
            if let Some(k) = low {
                self.items.remove(&k);
            }
        }
    }

    /// The `confirm` text remembered for `key`.
    pub fn ask(&self, key: &str) -> Option<&str> {
        self.asks.get(key).map(String::as_str)
    }

    /// "Reset ranking": forget every score, keep the pins.
    pub fn reset(&mut self) {
        self.items.clear();
    }

    pub fn pinned(&self, mode: &str, item: &str) -> bool {
        self.pins.iter().any(|p| p.mode == mode && p.item == item)
    }

    /// Pin, or unpin when pinned. Returns whether it is pinned now.
    pub fn toggle_pin(&mut self, pin: Pin) -> bool {
        if let Some(i) = self
            .pins
            .iter()
            .position(|p| p.mode == pin.mode && p.item == pin.item)
        {
            self.pins.remove(i);
            false
        } else {
            self.pins.push(pin);
            true
        }
    }

    /// Missing, unreadable or foreign (`v` ≠ 1) file = empty.
    pub fn load(path: &Path) -> Usage {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str::<Usage>(&s).ok())
            .filter(|u| u.v == 1)
            .unwrap_or_default()
    }

    /// Atomic write: private tmp file in the same dir, fsync, rename (0600).
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let dir = path.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(dir)?;
        let mut name = path.file_name().unwrap_or_default().to_os_string();
        name.push(format!(".{}.tmp", std::process::id()));
        let tmp = path.with_file_name(name);
        // a stale tmp file would keep its mode: start from none
        let _ = std::fs::remove_file(&tmp);
        let write = || -> std::io::Result<()> {
            let mut o = std::fs::OpenOptions::new();
            o.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
            let mut f = o.open(&tmp)?;
            f.write_all(serde_json::to_string(self)?.as_bytes())?;
            f.sync_all()?;
            std::fs::rename(&tmp, path)
        };
        let r = write();
        if r.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frecency_decay_halves_in_14_days() {
        let mut u = Usage::default();
        u.bump("m\u{1f}a", 100);
        u.bump("m\u{1f}a", 100);
        assert_eq!(u.decayed("m\u{1f}a", 100), 2.0);
        assert!((u.decayed("m\u{1f}a", 114) - 1.0).abs() < 1e-9);
        assert!((u.decayed("m\u{1f}a", 128) - 0.5).abs() < 1e-9);
        // a choice two weeks later: 1 (decayed) + 1
        u.bump("m\u{1f}a", 114);
        assert!((u.decayed("m\u{1f}a", 114) - 2.0).abs() < 1e-9);
        assert_eq!(u.decayed("m\u{1f}none", 114), 0.0);
    }

    #[test]
    fn frecency_evicts_lowest_at_cap() {
        let mut u = Usage::default();
        for i in 0..CAP {
            u.bump(&key("m", &i.to_string()), 200);
            u.bump(&key("m", &i.to_string()), 200);
        }
        // one old, weak key
        u.items.insert(key("m", "0"), (1.0, 100));
        u.bump(&key("m", "new"), 200);
        assert_eq!(u.items.len(), CAP);
        assert!(!u.items.contains_key(&key("m", "0")), "lowest evicted");
        assert!(u.items.contains_key(&key("m", "new")), "the new key stays");
    }

    #[test]
    fn usage_json_roundtrip_and_bad_file_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("palette").join(FILE);
        assert_eq!(Usage::load(&path), Usage::default());
        let mut u = Usage::default();
        u.bump(&key("apps", "firefox.desktop"), 20800);
        u.toggle_pin(Pin {
            mode: "apps".into(),
            item: "firefox.desktop".into(),
            title: "Firefox".into(),
            url: None,
        });
        u.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            text,
            r#"{"v":1,"items":{"apps\u001ffirefox.desktop":[1.0,20800]},"pins":[{"mode":"apps","item":"firefox.desktop","title":"Firefox"}]}"#
        );
        assert_eq!(Usage::load(&path), u);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let left = std::fs::read_dir(path.parent().unwrap()).unwrap().count();
        assert_eq!(left, 1, "no tmp file left");
        std::fs::write(&path, "{not json").unwrap();
        assert_eq!(Usage::load(&path), Usage::default());
        std::fs::write(&path, r#"{"v":2,"items":{},"pins":[]}"#).unwrap();
        assert_eq!(Usage::load(&path), Usage::default());
    }

    #[test]
    fn pin_unpin_roundtrip() {
        let mut u = Usage::default();
        let p = Pin {
            mode: "m".into(),
            item: "a".into(),
            title: "A".into(),
            url: None,
        };
        assert!(u.toggle_pin(p.clone()));
        assert!(u.pinned("m", "a"));
        assert!(!u.toggle_pin(p));
        assert!(!u.pinned("m", "a"));
        assert!(u.pins.is_empty());
    }

    #[test]
    fn reset_clears_items_keeps_pins() {
        let mut u = Usage::default();
        u.bump(&key("m", "a"), 1);
        u.toggle_pin(Pin {
            mode: "m".into(),
            item: "a".into(),
            title: "A".into(),
            url: None,
        });
        u.reset();
        assert!(u.items.is_empty());
        assert_eq!(u.pins.len(), 1);
    }
}
