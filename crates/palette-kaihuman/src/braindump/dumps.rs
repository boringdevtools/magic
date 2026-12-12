//! Old local dumps (`$XDG_DATA_HOME/kaihuman/dumps/<id>.txt`, the last 25 kept), from before
//! braindumps. Never sent anywhere; `d` lists them to copy, save or delete. Port of REF `dumps.rs`
//! (`export` dropped: saving to a file is the host's `save_as` effect).

use std::path::{Path, PathBuf};

use super::store::modified_ms;

/// How many dumps are kept; saving one more removes the least recently edited.
pub const LIMIT: usize = 25;

#[derive(Clone, Debug, PartialEq)]
pub struct Dump {
    pub id: String,
    pub text: String,
    pub updated_at: u64,
}

/// Digits only, so an id can never name a file outside the directory.
pub fn is_dump_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 20 && id.bytes().all(|b| b.is_ascii_digit())
}

fn file(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{id}.txt"))
}

/// A dump's first non-empty line, ≤ 60 chars (`dumpTitle`).
pub fn dump_title(text: &str) -> String {
    let line = text
        .split('\n')
        .find(|l| !l.trim().is_empty())
        .map(str::trim)
        .unwrap_or("");
    if line.is_empty() {
        return "(blank)".into();
    }
    if line.encode_utf16().count() > 60 {
        format!("{}…", line.chars().take(59).collect::<String>())
    } else {
        line.to_string()
    }
}

/// Every dump, most recently edited first.
pub fn list(dir: &Path) -> Vec<Dump> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut dumps: Vec<Dump> = entries
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            let id = path
                .file_name()?
                .to_str()?
                .strip_suffix(".txt")?
                .to_string();
            if !is_dump_id(&id) {
                return None;
            }
            let text = std::fs::read_to_string(&path).ok()?;
            Some(Dump {
                id,
                text,
                updated_at: modified_ms(&path),
            })
        })
        .collect();
    dumps.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| b.id.cmp(&a.id))
    });
    dumps
}

/// Writes a dump (a new one when `id` is `None`) and answers its id; empty text deletes it.
/// Past [`LIMIT`] the least recently edited ones are removed.
pub fn save(
    dir: &Path,
    id: Option<&str>,
    text: &str,
    now_ms: u64,
) -> Result<Option<String>, String> {
    if let Some(id) = id
        && !is_dump_id(id)
    {
        return Err(format!("{id} is not a dump"));
    }
    if text.is_empty() {
        if let Some(id) = id {
            match std::fs::remove_file(file(dir, id)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(format!("could not delete the dump: {e}"));
                }
                _ => {}
            }
        }
        return Ok(None);
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    let id = match id {
        Some(id) => id.to_string(),
        None => (now_ms..)
            .map(|c| c.to_string())
            .find(|c| !file(dir, c).exists())
            .unwrap_or_default(),
    };
    std::fs::write(file(dir, &id), text).map_err(|e| format!("could not save the dump: {e}"))?;
    for old in list(dir).into_iter().skip(LIMIT) {
        let _ = std::fs::remove_file(file(dir, &old.id));
    }
    Ok(Some(id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    fn touch(dir: &Path, id: &str, seconds: u64) {
        let f = std::fs::File::options()
            .write(true)
            .open(file(dir, id))
            .unwrap();
        f.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds))
            .unwrap();
    }

    #[test]
    fn creates_updates_and_lists_the_most_recently_edited_first() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("dumps");
        let first = save(&dir, None, "one", 1000).unwrap().unwrap();
        let second = save(&dir, None, "two", 1000).unwrap().unwrap();
        assert_eq!((first.as_str(), second.as_str()), ("1000", "1001"));
        touch(&dir, "1000", 10);
        touch(&dir, "1001", 20);
        assert_eq!(list(&dir)[0].text, "two");
        save(&dir, Some("1000"), "one, edited", 0).unwrap();
        touch(&dir, "1000", 30);
        let dumps = list(&dir);
        assert_eq!(dumps[0].id, "1000");
        assert_eq!(dumps[0].text, "one, edited");
    }

    #[test]
    fn deletes_a_dump_saved_empty_and_creates_none() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("dumps");
        assert_eq!(save(&dir, None, "", 1).unwrap(), None);
        assert!(!dir.exists());
        save(&dir, Some("1"), "x", 1).unwrap();
        assert_eq!(save(&dir, Some("1"), "", 2).unwrap(), None);
        assert!(list(&dir).is_empty());
    }

    #[test]
    fn keeps_the_last_twenty_five() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("dumps");
        for i in 0..LIMIT as u64 {
            save(&dir, Some(&i.to_string()), "x", 0).unwrap();
            touch(&dir, &i.to_string(), 100 + i);
        }
        save(&dir, None, "newest", 1000).unwrap();
        touch(&dir, "1000", 10_000);
        let ids: Vec<String> = list(&dir).into_iter().map(|d| d.id).collect();
        assert_eq!(ids.len(), LIMIT);
        assert_eq!(ids[0], "1000");
        assert!(!ids.contains(&"0".to_string()));
    }

    #[test]
    fn refuses_ids_that_are_not_its_own() {
        let t = tempfile::tempdir().unwrap();
        for bad in ["../x", "a", "", "1/2", "123456789012345678901"] {
            assert!(save(t.path(), Some(bad), "x", 0).is_err(), "{bad}");
        }
        assert!(is_dump_id("1695465015123"));
    }

    #[test]
    fn titles() {
        assert_eq!(dump_title("\n  first \nx"), "first");
        assert_eq!(dump_title(" \n"), "(blank)");
        assert_eq!(dump_title(&"a".repeat(70)).chars().count(), 60);
    }
}
