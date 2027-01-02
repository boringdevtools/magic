//! Writing an entry by hand: the palette's editor window on a private file. When it closes, its
//! text is the newest entry and on the clipboard.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::store::{self, Store};

/// Opens the editor on `text` and waits for it on a thread. `old` = the entry to replace.
pub fn start(file: &Path, old: Option<String>, text: String, max: usize, days: u32) {
    let file = file.to_path_buf();
    std::thread::spawn(move || {
        let edited = match in_window(&file, &text) {
            Ok(t) => t,
            Err(e) => return palette_core::fx::notify::notify("Clipboard", &e),
        };
        let Some(new) = changed(&text, edited) else {
            return;
        };
        if let Err(e) = save(&file, old.as_deref(), &new, max, days) {
            palette_core::fx::notify::notify("Clipboard", &e);
        }
    });
}

/// `None` = nothing to keep. Editors end a file with a line break; that alone is no change.
fn changed(old: &str, new: String) -> Option<String> {
    let new = match new.strip_suffix('\n') {
        Some(s) if !old.ends_with('\n') => s.to_string(),
        _ => new,
    };
    (new != old && !new.trim().is_empty()).then_some(new)
}

fn save(file: &Path, old: Option<&str>, new: &str, max: usize, days: u32) -> Result<(), String> {
    if new.len() > store::MAX_TEXT {
        return Err("The text is too long to keep.".into());
    }
    Store::update(file, |s| s.rewrite(old, new, super::now(), max, days))
        .map_err(|e| format!("could not save: {e}"))?;
    palette_core::fx::clip::copy(new)
}

fn in_window(file: &Path, text: &str) -> Result<String, String> {
    let dir = store::blob_dir(file);
    let name = format!("edit-{}.txt", super::now());
    let path = Removed(dir.join(name));
    store::write_blob(file, &path.0, text.as_bytes())
        .map_err(|e| format!("could not write: {e}"))?;
    let magic = crate::tools_magic::find_magic().ok_or("magic is not installed")?;
    let out = Command::new(magic)
        .args(["palette", "edit", "--wait", "--title", "Clipboard"])
        .arg(&path.0)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("could not open the editor: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("the editor failed: {}", err.trim()));
    }
    std::fs::read_to_string(&path.0).map_err(|e| format!("could not read the text: {e}"))
}

struct Removed(PathBuf);

impl Drop for Removed {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_counts_as_a_change() {
        let c = |a: &str, b: &str| changed(a, b.to_string());
        assert_eq!(c("a", "a\n"), None);
        assert_eq!(c("a\n", "a\n"), None);
        assert_eq!(c("a", " \n"), None);
        assert_eq!(c("a", "b\n").as_deref(), Some("b"));
        assert_eq!(c("a\n", "b\n").as_deref(), Some("b\n"));
    }
}
