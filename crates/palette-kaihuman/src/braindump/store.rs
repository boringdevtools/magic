//! One repository's braindumps on this machine. Port of REF `braindumps.rs` (`Store`).
//!
//! `$XDG_DATA_HOME/kaihuman/braindumps/<owner>/<name>/`: `<id>.md` is the text, `<id>.json` what
//! GitHub last had ([`Synced`]). Together they say what a sync has to do (`reconcile.rs`).

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use serde::{Deserialize, Serialize};

use crate::cache::{read_json, write_atomic, write_json};
use crate::config::is_repo_name;
use crate::formats::braindumps::{BRAINDUMP_FOLDER, BraindumpId, braindump_title};

/// Digits only (1-20): the creation time in ms.
pub fn is_braindump_id(id: &str) -> bool {
    BraindumpId::new(id).is_some()
}

/// `.kh/braindumps/<id>.md`.
pub fn repo_path(id: &str) -> String {
    format!("{BRAINDUMP_FOLDER}/{id}.md")
}

/// The list title (`braindumpTitle`).
pub fn title(text: &str) -> String {
    braindump_title(text)
}

/// `{ id, text, updatedAt, synced }`, as `Braindump` in REF `protocol.ts`.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Braindump {
    pub id: String,
    pub text: String,
    pub updated_at: u64,
    pub synced: bool,
}

/// The version GitHub last had and its text.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Synced {
    pub sha: String,
    pub text: String,
}

/// Held for every look at the files that is followed by a write, so a save from the editor and a
/// sync never interleave there. Never held across a GitHub call.
static FILES: Mutex<()> = Mutex::new(());

fn files() -> MutexGuard<'static, ()> {
    FILES.lock().unwrap_or_else(|p| p.into_inner())
}

pub struct Store {
    dir: PathBuf,
}

pub(crate) fn modified_ms(path: &Path) -> u64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as u64)
}

fn remove(path: &Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("could not delete {}: {e}", path.display()))
        }
        _ => Ok(()),
    }
}

impl Store {
    /// `root` = `Env::braindumps_dir()`.
    pub fn new(root: &Path, repo: &str) -> Result<Self, String> {
        if !is_repo_name(repo) {
            return Err(format!("{repo} is not an owner/name repository"));
        }
        Ok(Store {
            dir: root.join(repo),
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn text_file(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.md"))
    }

    fn synced_file(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }

    fn text_of(&self, id: &str) -> Option<String> {
        std::fs::read_to_string(self.text_file(id)).ok()
    }

    fn synced_of(&self, id: &str) -> Option<Synced> {
        read_json(&self.synced_file(id))
    }

    fn write_text(&self, id: &str, text: &str) -> Result<(), String> {
        write_atomic(&self.text_file(id), text.as_bytes())
            .map_err(|e| format!("could not save the braindump: {e}"))
    }

    /// Every id with a text or a sync record, sorted.
    pub fn ids(&self) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut ids: Vec<String> = entries
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                let id = name
                    .strip_suffix(".md")
                    .or_else(|| name.strip_suffix(".json"))?;
                is_braindump_id(id).then(|| id.to_string())
            })
            .collect();
        ids.sort();
        ids.dedup();
        ids
    }

    /// The braindumps with a text here, most recently edited first.
    pub fn list(&self) -> Vec<Braindump> {
        let _f = files();
        let mut list: Vec<Braindump> = self
            .ids()
            .into_iter()
            .filter_map(|id| {
                let text = self.text_of(&id)?;
                let synced = self.synced_of(&id).is_some_and(|s| s.text == text);
                Some(Braindump {
                    updated_at: modified_ms(&self.text_file(&id)),
                    id,
                    text,
                    synced,
                })
            })
            .collect();
        list.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| b.id.cmp(&a.id))
        });
        list
    }

    /// The text here, if any.
    pub fn get(&self, id: &str) -> Option<String> {
        if !is_braindump_id(id) {
            return None;
        }
        let _f = files();
        self.text_of(id)
    }

    /// Saves here only; GitHub follows on the next sync. A new braindump (no `id`) is created
    /// only once it has text; empty text deletes it and answers `None`.
    pub fn save(
        &self,
        id: Option<&str>,
        text: &str,
        now_ms: u64,
    ) -> Result<Option<String>, String> {
        if let Some(id) = id
            && !is_braindump_id(id)
        {
            return Err(format!("{id} is not a braindump"));
        }
        let _f = files();
        if text.is_empty() {
            if let Some(id) = id {
                remove(&self.text_file(id))?;
            }
            return Ok(None);
        }
        let id = match id {
            Some(id) => id.to_string(),
            None => self.free_id(now_ms),
        };
        self.write_text(&id, text)?;
        Ok(Some(id))
    }

    /// The first id from `now_ms` on that names nothing here, not even a delete still to sync.
    fn free_id(&self, now_ms: u64) -> String {
        (now_ms..)
            .map(|c| c.to_string())
            .find(|c| !self.text_file(c).exists() && !self.synced_file(c).exists())
            .unwrap_or_default()
    }

    pub(crate) fn snapshot(&self, id: &str) -> (Option<String>, Option<Synced>) {
        let _f = files();
        (self.text_of(id), self.synced_of(id))
    }

    pub(crate) fn record(&self, id: &str, synced: &Synced) -> Result<(), String> {
        let _f = files();
        write_json(&self.synced_file(id), synced)
    }

    pub(crate) fn forget(&self, id: &str) -> Result<(), String> {
        let _f = files();
        remove(&self.synced_file(id))
    }

    /// Takes GitHub's version, unless the text here changed since `expected` was read.
    pub(crate) fn take(
        &self,
        id: &str,
        expected: Option<&str>,
        synced: Synced,
    ) -> Result<(), String> {
        let _f = files();
        if self.text_of(id).as_deref() != expected {
            return Ok(());
        }
        self.write_text(id, &synced.text)?;
        write_json(&self.synced_file(id), &synced)
    }

    /// Drops a synced braindump GitHub no longer has, unless it was edited meanwhile.
    pub(crate) fn drop_if_unchanged(&self, id: &str, synced: &Synced) -> Result<(), String> {
        let _f = files();
        match self.text_of(id) {
            Some(text) if text != synced.text => Ok(()),
            _ => {
                remove(&self.text_file(id))?;
                remove(&self.synced_file(id))
            }
        }
    }
}

/// The file name offered when saving a braindump: a slug of its first line, ≤ 40 bytes.
pub fn suggested_filename(text: &str) -> String {
    const MAX: usize = 40;
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let line = line.trim_start_matches(['#', ' ']);
    let mut slug = String::new();
    for c in line.chars().flat_map(char::to_lowercase) {
        if c.is_alphanumeric() {
            slug.push(c);
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let mut slug = slug.trim_matches('-').to_string();
    if slug.len() > MAX {
        let mut end = MAX;
        while !slug.is_char_boundary(end) {
            end -= 1;
        }
        slug.truncate(end);
        slug = slug.trim_end_matches('-').to_string();
    }
    if slug.is_empty() {
        slug = "braindump".to_string();
    }
    format!("{slug}.md")
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn store() -> (tempfile::TempDir, Store) {
        let t = tempfile::tempdir().unwrap();
        let s = Store::new(t.path(), "o/r").unwrap();
        (t, s)
    }

    #[test]
    fn saves_lists_and_deletes_here() {
        let (_t, s) = store();
        assert_eq!(
            s.save(None, "", 1).unwrap(),
            None,
            "untouched new = never created"
        );
        assert!(s.ids().is_empty());
        let id = s.save(None, "# Plan\n- a", 1_000).unwrap().unwrap();
        assert_eq!(id, "1000");
        assert!(s.dir().ends_with("o/r"));
        assert_eq!(s.get(&id).as_deref(), Some("# Plan\n- a"));
        let l = s.list();
        assert_eq!((l[0].text.as_str(), l[0].synced), ("# Plan\n- a", false));
        s.record(
            &id,
            &Synced {
                sha: "v1".into(),
                text: "# Plan\n- a".into(),
            },
        )
        .unwrap();
        assert!(s.list()[0].synced);
        assert_eq!(s.save(Some(&id), "", 2).unwrap(), None);
        assert!(s.list().is_empty());
        assert_eq!(
            s.ids(),
            ["1000"],
            "the sync record stays until the delete is synced"
        );
    }

    #[test]
    fn keeps_a_new_id_clear_of_a_delete_still_to_be_sent() {
        let (_t, s) = store();
        s.record(
            "5",
            &Synced {
                sha: "v1".into(),
                text: "x".into(),
            },
        )
        .unwrap();
        assert_eq!(s.save(None, "y", 5).unwrap().as_deref(), Some("6"));
        for bad in ["../x", "a", "", "1/2"] {
            assert!(s.save(Some(bad), "x", 0).is_err(), "{bad}");
        }
        assert!(Store::new(Path::new("/tmp"), "../etc").is_err());
        assert_eq!(s.get("../x"), None);
    }

    #[test]
    fn take_and_drop_respect_edits_made_meanwhile() {
        let (_t, s) = store();
        let theirs = Synced {
            sha: "v2".into(),
            text: "theirs".into(),
        };
        s.save(Some("7"), "mine", 0).unwrap();
        s.take("7", Some("other"), theirs.clone()).unwrap();
        assert_eq!(s.get("7").as_deref(), Some("mine"));
        s.take("7", Some("mine"), theirs.clone()).unwrap();
        assert_eq!(s.get("7").as_deref(), Some("theirs"));
        s.save(Some("7"), "edited", 0).unwrap();
        s.drop_if_unchanged("7", &theirs).unwrap();
        assert_eq!(s.get("7").as_deref(), Some("edited"));
        s.save(Some("7"), "theirs", 0).unwrap();
        s.drop_if_unchanged("7", &theirs).unwrap();
        assert!(s.ids().is_empty());
    }

    #[test]
    fn titles_like_the_start_page() {
        assert_eq!(title("\n  ## Release plan \n- one"), "Release plan");
        assert_eq!(title("#\n# Real"), "Real");
        assert_eq!(title(" \n"), "(blank)");
        let long = title(&"ä".repeat(100));
        assert_eq!(long.chars().count(), 60);
        assert!(long.ends_with('…'));
    }

    #[test]
    fn names_files_in_the_braindump_folder() {
        assert_eq!(
            repo_path("1790000000000"),
            ".kh/braindumps/1790000000000.md"
        );
        assert!(is_braindump_id("1790000000000"));
        assert!(!is_braindump_id("123456789012345678901"));
    }

    #[test]
    fn suggests_a_file_name() {
        assert_eq!(
            suggested_filename("# Release Plan\nbody"),
            "release-plan.md"
        );
        assert_eq!(
            suggested_filename("\n  \n## Hello, World!  \nx"),
            "hello-world.md"
        );
        assert_eq!(suggested_filename("   \n"), "braindump.md");
        assert_eq!(suggested_filename("?!# --"), "braindump.md");
        let long = suggested_filename(&format!("{} tail", "word ".repeat(20)));
        assert!(
            long.len() <= 43 && long.ends_with(".md") && !long.contains("-."),
            "{long}"
        );
        let multi = suggested_filename(&"ä".repeat(100));
        assert!(multi.ends_with(".md") && multi.len() <= 43, "{multi}");
        assert!(multi.starts_with("äää"));
    }
}
