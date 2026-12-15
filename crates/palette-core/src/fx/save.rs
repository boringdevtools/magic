//! `save_as`: write text to a new file, never overwriting (`create_new`).

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

use super::{FxResult, home};

/// A safe file name from what a plugin suggests: no directories, no leading dots, `.md` when
/// there is no extension.
pub fn clean_name(suggested: &str) -> String {
    let base = suggested.rsplit(['/', '\\']).next().unwrap_or("");
    let base: String = base.chars().filter(|c| !c.is_control()).collect();
    let base = base.trim().trim_start_matches('.');
    let base = if base.is_empty() { "note" } else { base };
    if Path::new(base).extension().is_some() {
        base.to_string()
    } else {
        format!("{base}.md")
    }
}

/// Where saves go: `XDG_DOWNLOAD_DIR` from `user-dirs.dirs`, else `~/Downloads` when it exists, else `$HOME`.
pub fn default_dir(home: &Path, user_dirs: Option<&str>) -> PathBuf {
    let from_file = user_dirs.and_then(|t| {
        t.lines().find_map(|l| {
            let v = l
                .trim()
                .strip_prefix("XDG_DOWNLOAD_DIR=")?
                .trim()
                .trim_matches('"');
            Some(PathBuf::from(v.replace("$HOME", &home.to_string_lossy())))
        })
    });
    match from_file {
        Some(d) if d.is_absolute() && d.is_dir() => d,
        _ if home.join("Downloads").is_dir() => home.join("Downloads"),
        _ => home.to_path_buf(),
    }
}

/// Write `text` as `dir/<name>`; when the name is taken, `name (2).ext`, `(3)`… Returns the path.
pub fn save_in(dir: &Path, suggested: &str, text: &str) -> FxResult<PathBuf> {
    save_bytes_in(dir, suggested, text.as_bytes())
}

/// [`save_in`] for bytes (an image from the clipboard history).
pub fn save_bytes_in(dir: &Path, suggested: &str, bytes: &[u8]) -> FxResult<PathBuf> {
    let name = clean_name(suggested);
    let p = Path::new(&name);
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("note");
    let ext = p.extension().and_then(|s| s.to_str()).unwrap_or("md");
    for n in 1..1000 {
        let file = if n == 1 {
            name.clone()
        } else {
            format!("{stem} ({n}).{ext}")
        };
        let path = dir.join(file);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                f.write_all(bytes)
                    .map_err(|e| format!("could not write {}: {e}", path.display()))?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("could not write {}: {e}", path.display())),
        }
    }
    Err("too many files with that name".into())
}

pub fn save_as(suggested: &str, text: &str) -> FxResult<PathBuf> {
    save_bytes_as(suggested, text.as_bytes())
}

/// [`save_as`] for bytes.
pub fn save_bytes_as(suggested: &str, bytes: &[u8]) -> FxResult<PathBuf> {
    let h = home();
    let cfg = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| h.join(".config"));
    let ud = std::fs::read_to_string(cfg.join("user-dirs.dirs")).ok();
    save_bytes_in(&default_dir(&h, ud.as_deref()), suggested, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_name_table() {
        for (i, o) in [
            ("hello-world", "hello-world.md"),
            ("a.txt", "a.txt"),
            ("../../etc/passwd", "passwd.md"),
            ("/abs/x.md", "x.md"),
            (".hidden", "hidden.md"),
            ("", "note.md"),
            ("..", "note.md"),
            ("a\nb.md", "ab.md"),
            ("dir\\f.md", "f.md"),
        ] {
            assert_eq!(clean_name(i), o, "{i:?}");
        }
    }

    #[test]
    fn never_overwrites() {
        let t = tempfile::tempdir().unwrap();
        let a = save_in(t.path(), "idea", "one").unwrap();
        let b = save_in(t.path(), "idea", "two").unwrap();
        let c = save_in(t.path(), "idea.md", "three").unwrap();
        assert_eq!(a.file_name().unwrap(), "idea.md");
        assert_eq!(b.file_name().unwrap(), "idea (2).md");
        assert_eq!(c.file_name().unwrap(), "idea (3).md");
        assert_eq!(std::fs::read_to_string(a).unwrap(), "one");
        assert_eq!(std::fs::read_to_string(b).unwrap(), "two");
    }

    #[test]
    fn missing_dir_is_an_error() {
        assert!(
            save_in(Path::new("/nonexistent-dir-x"), "a", "b")
                .unwrap_err()
                .contains("could not write")
        );
    }

    #[test]
    fn default_dir_table() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        assert_eq!(default_dir(h, None), h);
        std::fs::create_dir(h.join("Downloads")).unwrap();
        assert_eq!(default_dir(h, None), h.join("Downloads"));
        std::fs::create_dir(h.join("dl")).unwrap();
        assert_eq!(
            default_dir(h, Some("XDG_DOWNLOAD_DIR=\"$HOME/dl\"\n")),
            h.join("dl")
        );
        assert_eq!(
            default_dir(h, Some("XDG_DOWNLOAD_DIR=\"$HOME/none\"")),
            h.join("Downloads")
        );
    }
}
