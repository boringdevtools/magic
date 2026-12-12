//! Command history: in-memory lines, loaded from a file in a thread.
use std::cell::{Ref, RefCell};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;

struct Inner {
    lines: Vec<String>,
    loader: Option<JoinHandle<Vec<String>>>,
    path: Option<PathBuf>,
}

/// Command history: in-memory lines oldest→newest, loaded from a file in a thread; joins on first use.
pub struct History {
    inner: RefCell<Inner>,
}

impl History {
    /// In-memory history, no file.
    pub fn new(lines: Vec<String>) -> History {
        let inner = Inner {
            lines,
            loader: None,
            path: None,
        };
        History {
            inner: RefCell::new(inner),
        }
    }

    /// Load `path` (last `size` lines) in a thread; errors give an empty history.
    pub fn spawn_load(path: PathBuf, size: usize) -> History {
        let p = path.clone();
        let loader = std::thread::spawn(move || load_file(&p, size).unwrap_or_default());
        let inner = Inner {
            lines: Vec::new(),
            loader: Some(loader),
            path: Some(path),
        };
        History {
            inner: RefCell::new(inner),
        }
    }

    fn join(&self) {
        let mut i = self.inner.borrow_mut();
        if let Some(h) = i.loader.take() {
            let mut loaded = h.join().unwrap_or_default();
            loaded.append(&mut i.lines);
            i.lines = loaded;
        }
    }

    /// All entries, oldest→newest (joins the loader on first call).
    pub fn entries(&self) -> Ref<'_, Vec<String>> {
        self.join();
        Ref::map(self.inner.borrow(), |i| &i.lines)
    }

    /// Add a line: skips blank, space-led and consecutive duplicate lines; appends to the file.
    pub fn add(&self, line: &str) {
        if line.starts_with(' ') || line.trim().is_empty() {
            return;
        }
        self.join();
        let mut i = self.inner.borrow_mut();
        if i.lines.last().map(String::as_str) == Some(line) {
            return;
        }
        i.lines.push(line.to_string());
        if let Some(p) = &i.path {
            let _ = append(p, line);
        }
    }
}

fn append(p: &Path, line: &str) -> std::io::Result<()> {
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)?;
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(p)?;
    f.write_all(format!("{}\n", escape(line)).as_bytes())
}

/// Lines starting with `prefix`, newest first, each text once, excluding `prefix` itself.
pub fn prefix_iter<'a>(lines: &'a [String], prefix: &'a str) -> impl Iterator<Item = &'a str> + 'a {
    let mut seen = std::collections::HashSet::new();
    lines
        .iter()
        .rev()
        .map(String::as_str)
        .filter(move |l| l.starts_with(prefix) && *l != prefix && seen.insert(*l))
}

/// Newest line that starts with `prefix` and is longer (for inline suggestions).
pub fn suggest<'a>(lines: &'a [String], prefix: &str) -> Option<&'a str> {
    if prefix.trim().is_empty() {
        return None;
    }
    lines
        .iter()
        .rev()
        .map(String::as_str)
        .find(|l| l.len() > prefix.len() && l.starts_with(prefix))
}

/// `\` → `\\`, newline → `\n`.
pub fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\n', "\\n")
}

/// Inverse of [`escape`]; unknown `\x` keeps `x`.
pub fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some(x) => out.push(x),
            None => out.push('\\'),
        }
    }
    out
}

/// Read the last `size` lines; a file over `2*size` lines is rewritten to `size` lines.
pub fn load_file(path: &Path, size: usize) -> std::io::Result<Vec<String>> {
    let bytes = std::fs::read(path)?;
    let text = String::from_utf8_lossy(&bytes);
    let all: Vec<&str> = text.lines().collect();
    let start = all.len().saturating_sub(size);
    if all.len() > 2 * size {
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".tmp");
        let mut body = all[start..].join("\n");
        body.push('\n');
        let mut body = body.into_bytes();
        // Keep lines another msh appended since our read.
        if let Ok(now) = std::fs::read(path)
            && now.len() > bytes.len()
        {
            body.extend_from_slice(&now[bytes.len()..]);
        }
        {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp)?;
            f.write_all(&body)?;
        }
        std::fs::rename(&tmp, path)?;
    }
    Ok(all[start..].iter().map(|l| unescape(l)).collect())
}

#[cfg(test)]
mod tests {
    #[test]
    fn load_invalid_utf8_is_lossy() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("h");
        std::fs::write(&p, b"ok\nbad \xff\n").unwrap();
        let v = load_file(&p, 10).unwrap();
        assert_eq!(v, ["ok", "bad \u{fffd}"]);
    }

    use super::*;

    #[test]
    fn trim_keeps_mode_0600() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("h");
        write_n(&p, 50);
        load_file(&p, 10).unwrap();
        let m = std::fs::metadata(&p).unwrap().permissions().mode();
        assert_eq!(m & 0o777, 0o600);
    }

    fn v(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    fn write_n(p: &Path, n: usize) {
        let body: String = (0..n).map(|i| format!("cmd {i}\n")).collect();
        std::fs::write(p, body).unwrap();
    }

    #[test]
    fn escape_round_trip() {
        for s in ["a\nb", "c\\d", "x\\ny\n", "plain"] {
            assert_eq!(unescape(&escape(s)), s);
        }
        assert_eq!(escape("a\nb"), "a\\nb");
        assert_eq!(unescape("\\q"), "q");
    }

    #[test]
    fn load_keeps_last_without_trim() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("h");
        write_n(&p, 15_000);
        let l = load_file(&p, 10_000).unwrap();
        assert_eq!(l.len(), 10_000);
        assert_eq!(l[0], "cmd 5000");
        assert_eq!(std::fs::read_to_string(&p).unwrap().lines().count(), 15_000);
    }

    #[test]
    fn load_trims_big_file() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("h");
        write_n(&p, 25_000);
        let l = load_file(&p, 10_000).unwrap();
        assert_eq!(l.len(), 10_000);
        let disk = std::fs::read_to_string(&p).unwrap();
        assert_eq!(disk.lines().count(), 10_000);
        assert_eq!(disk.lines().next(), Some("cmd 15000"));
        assert_eq!(disk.lines().last(), Some("cmd 24999"));
        assert!(!d.path().join("h.tmp").exists());
    }

    #[test]
    fn spawn_load_and_add() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("sub/h");
        std::fs::create_dir_all(d.path().join("sub")).unwrap();
        std::fs::write(&p, "one\ntwo\n").unwrap();
        let h = History::spawn_load(p.clone(), 100);
        assert_eq!(*h.entries(), v(&["one", "two"]));
        h.add("two");
        h.add(" secret");
        h.add("  ");
        h.add("a\nb");
        assert_eq!(*h.entries(), v(&["one", "two", "a\nb"]));
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "one\ntwo\na\\nb\n");
    }

    #[test]
    fn missing_file_is_empty() {
        let d = tempfile::tempdir().unwrap();
        let h = History::spawn_load(d.path().join("nope/h"), 10);
        assert!(h.entries().is_empty());
        h.add("x");
        assert_eq!(h.entries().len(), 1);
    }

    #[test]
    fn prefix_newest_first_dedup() {
        let l = v(&["git a", "ls", "git b", "git a"]);
        assert_eq!(
            prefix_iter(&l, "gi").collect::<Vec<_>>(),
            ["git a", "git b"]
        );
    }

    #[test]
    fn suggest_newest() {
        let l = v(&["git push", "git pull", "ls", "git p"]);
        assert_eq!(suggest(&l, "git p"), Some("git pull"));
        assert_eq!(suggest(&l, ""), None);
        assert_eq!(suggest(&l, "  "), None);
    }

    #[test]
    fn suggest_scan_is_fast() {
        let l: Vec<String> = (0..10_000).map(|i| format!("command number {i}")).collect();
        let t = std::time::Instant::now();
        assert_eq!(suggest(&l, "zzz"), None);
        let e = t.elapsed();
        println!("suggest scan: {e:?}");
        assert!(e.as_millis() < 5);
    }
}
