//! What the editor keeps between runs, below `<state>/edit`: recent files and the zoom
//! (`state.json`), and the text of windows that ended without saving (`unsaved/`).

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::editor_host::{make_private_dir, write_private};

/// Recent files kept.
const RECENTS: usize = 50;
pub const ZOOM_MIN: f64 = 0.5;
pub const ZOOM_MAX: f64 = 3.0;

#[derive(Debug, Clone)]
pub struct Store {
    dir: PathBuf,
}

#[derive(Debug, Clone, PartialEq)]
pub struct State {
    /// Newest first.
    pub recents: Vec<PathBuf>,
    pub zoom: f64,
}

/// Text a window left behind.
#[derive(Debug, Clone, PartialEq)]
pub struct Left {
    pub file: PathBuf,
    pub text: String,
    /// Unix seconds.
    pub at: i64,
}

/// FNV-1a: only a file name, the path itself is in the file.
fn hash(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    })
}

fn key(path: Option<&Path>) -> String {
    path.map(|p| p.display().to_string()).unwrap_or_default()
}

fn alive(pid: u32) -> bool {
    pid == std::process::id() || Path::new(&format!("/proc/{pid}")).exists()
}

impl Store {
    pub fn new(state: &Path) -> Store {
        Store {
            dir: state.join("edit"),
        }
    }

    pub fn load(&self) -> State {
        let v: Value = std::fs::read(self.dir.join("state.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        State {
            recents: v["recents"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|p| p.as_str().map(PathBuf::from))
                .collect(),
            zoom: v["zoom"].as_f64().unwrap_or(1.0).clamp(ZOOM_MIN, ZOOM_MAX),
        }
    }

    /// Read, change, write: several windows share the file.
    fn update(&self, f: impl FnOnce(&mut State)) {
        let mut s = self.load();
        f(&mut s);
        if make_private_dir(&self.dir) {
            let v = json!({"recents": s.recents, "zoom": s.zoom});
            let _ = write_private(&self.dir.join("state.json"), v.to_string().as_bytes());
        }
    }

    pub fn opened(&self, path: &Path) {
        self.update(|s| {
            s.recents.retain(|p| p != path);
            s.recents.insert(0, path.to_path_buf());
            s.recents.truncate(RECENTS);
        });
    }

    pub fn set_zoom(&self, zoom: f64) {
        self.update(|s| s.zoom = zoom);
    }

    fn unsaved(&self, path: Option<&Path>, pid: u32) -> PathBuf {
        let name = format!("{:016x}-{pid}.json", hash(&key(path)));
        self.dir.join("unsaved").join(name)
    }

    /// Keep this window's unsaved `text`.
    pub fn keep(&self, path: Option<&Path>, text: &str, at: i64) {
        let file = self.unsaved(path, std::process::id());
        if make_private_dir(&self.dir.join("unsaved")) {
            let v = json!({"path": key(path), "at": at, "text": text});
            let _ = write_private(&file, v.to_string().as_bytes());
        }
    }

    /// This window has nothing unsaved for `path`.
    pub fn forget(&self, path: Option<&Path>) {
        let _ = std::fs::remove_file(self.unsaved(path, std::process::id()));
    }

    /// The newest text left for `path` by a window that is gone.
    pub fn left(&self, path: Option<&Path>) -> Option<Left> {
        let start = format!("{:016x}-", hash(&key(path)));
        std::fs::read_dir(self.dir.join("unsaved"))
            .ok()?
            .filter_map(|e| {
                let file = e.ok()?.path();
                let name = file.file_name()?.to_str()?;
                let pid = name.strip_prefix(&start)?.strip_suffix(".json")?;
                if alive(pid.parse().ok()?) {
                    return None;
                }
                let v: Value = serde_json::from_slice(&std::fs::read(&file).ok()?).ok()?;
                (v["path"].as_str()? == key(path)).then_some(())?;
                Some(Left {
                    text: v["text"].as_str()?.to_string(),
                    at: v["at"].as_i64().unwrap_or(0),
                    file,
                })
            })
            .max_by_key(|l| l.at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_round_trip() {
        let d = tempfile::tempdir().unwrap();
        let s = Store::new(d.path());
        assert_eq!((s.load().recents.len(), s.load().zoom), (0, 1.0));
        for p in ["/a", "/b", "/a"] {
            s.opened(Path::new(p));
        }
        s.set_zoom(1.5);
        assert_eq!(s.load().recents, [Path::new("/a"), Path::new("/b")]);
        assert_eq!(s.load().zoom, 1.5);
        std::fs::write(d.path().join("edit/state.json"), "{oops").unwrap();
        assert_eq!(s.load().zoom, 1.0, "a broken file is an empty one");
    }

    #[test]
    fn unsaved_text_of_a_dead_window_only() {
        let d = tempfile::tempdir().unwrap();
        let s = Store::new(d.path());
        let p = Some(Path::new("/a"));
        s.keep(p, "mine", 5);
        assert_eq!(s.left(p), None, "this window is alive");
        // Pids end well below this one.
        std::fs::rename(
            s.unsaved(p, std::process::id()),
            s.unsaved(p, 4_000_000_000),
        )
        .unwrap();
        let l = s.left(p).unwrap();
        assert_eq!((l.text.as_str(), l.at), ("mine", 5));
        assert_eq!(s.left(Some(Path::new("/b"))), None);
        assert_eq!(s.left(None), None);
        s.keep(p, "x", 6);
        s.forget(p);
        assert!(!s.unsaved(p, std::process::id()).exists());
    }
}
