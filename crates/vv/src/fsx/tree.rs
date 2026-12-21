//! Lazy file tree over a root directory.

use super::ops;
use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub depth: usize,
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    /// Symlink (never expandable, even when it points at a directory).
    pub is_link: bool,
    pub open: bool,
}

fn is_real_dir(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())
}

#[derive(Debug)]
pub struct Tree {
    root: PathBuf,
    open: HashSet<PathBuf>,
    hidden: bool,
    rows: Vec<Row>,
}

impl Tree {
    /// New tree; the root is canonicalized and starts expanded.
    pub fn new(root: &Path) -> io::Result<Tree> {
        let root = root.canonicalize()?;
        if !root.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{} is not a directory", root.display()),
            ));
        }
        let mut t = Tree {
            root,
            open: HashSet::new(),
            hidden: false,
            rows: Vec::new(),
        };
        t.rebuild();
        Ok(t)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn rows(&self) -> Vec<Row> {
        self.rows.clone()
    }

    pub fn show_hidden(&self) -> bool {
        self.hidden
    }

    pub fn set_show_hidden(&mut self, on: bool) {
        self.hidden = on;
        self.rebuild();
    }

    pub fn is_open(&self, dir: &Path) -> bool {
        self.open.contains(dir)
    }

    pub fn expand(&mut self, dir: &Path) {
        if is_real_dir(dir) && dir.starts_with(&self.root) && dir != self.root {
            self.open.insert(dir.to_path_buf());
            self.rebuild();
        }
    }

    pub fn collapse(&mut self, dir: &Path) {
        if self.open.remove(dir) {
            self.rebuild();
        }
    }

    pub fn toggle(&mut self, dir: &Path) {
        if self.open.contains(dir) {
            self.collapse(dir);
        } else {
            self.expand(dir);
        }
    }

    /// Re-read the disk; open dirs that vanished are forgotten.
    pub fn refresh(&mut self) {
        self.open.retain(|p| is_real_dir(p));
        self.rebuild();
    }

    /// Expand every ancestor of `path` (under the root) so its row is visible.
    pub fn reveal(&mut self, path: &Path) {
        let Ok(path) = ops::resolve(&self.root, path) else {
            return;
        };
        let Ok(rel) = path.strip_prefix(&self.root) else {
            return;
        };
        let mut cur = self.root.clone();
        let comps: Vec<_> = rel.components().collect();
        for c in comps.iter().take(comps.len().saturating_sub(1)) {
            cur.push(c.as_os_str());
            if is_real_dir(&cur) {
                self.open.insert(cur.clone());
            }
        }
        self.rebuild();
    }

    pub fn create(&mut self, parent: &Path, name: &str) -> io::Result<PathBuf> {
        let p = ops::create(&self.root, parent, name)?;
        self.reveal(&p);
        Ok(p)
    }

    pub fn rename(&mut self, from: &Path, to: &Path) -> io::Result<PathBuf> {
        let p = ops::rename(&self.root, from, to)?;
        let from = &ops::resolve(&self.root, from)?;
        // Moved dirs keep their open state (and those of their children).
        let moved: Vec<PathBuf> = self
            .open
            .iter()
            .filter(|o| o.starts_with(from))
            .cloned()
            .collect();
        for o in moved {
            self.open.remove(&o);
            if let Ok(rest) = o.strip_prefix(from) {
                self.open.insert(p.join(rest));
            }
        }
        self.reveal(&p);
        Ok(p)
    }

    pub fn delete(&mut self, path: &Path) -> io::Result<()> {
        ops::delete(&self.root, path)?;
        self.refresh();
        Ok(())
    }

    pub fn copy(&mut self, from: &Path, to: &Path) -> io::Result<PathBuf> {
        let p = ops::copy(&self.root, from, to)?;
        self.reveal(&p);
        Ok(p)
    }

    fn rebuild(&mut self) {
        let mut rows = Vec::new();
        self.walk(&self.root, 0, &mut rows);
        self.rows = rows;
    }

    fn walk(&self, dir: &Path, depth: usize, out: &mut Vec<Row>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        let mut ents: Vec<(String, PathBuf, bool, bool)> = rd
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                if !self.hidden && name.starts_with('.') {
                    return None;
                }
                let path = e.path();
                let md = std::fs::symlink_metadata(&path).ok();
                let is_dir = md.as_ref().is_some_and(|m| m.is_dir());
                let is_link = md.is_some_and(|m| m.file_type().is_symlink());
                Some((name, path, is_dir, is_link))
            })
            .collect();
        ents.sort_by(|a, b| {
            b.2.cmp(&a.2)
                .then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase()))
                .then_with(|| a.0.cmp(&b.0))
        });
        for (name, path, is_dir, is_link) in ents {
            let open = is_dir && self.open.contains(&path);
            out.push(Row {
                depth,
                name,
                path: path.clone(),
                is_dir,
                is_link,
                open,
            });
            if open {
                self.walk(&path, depth + 1, out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn fixture() -> (tempfile::TempDir, Tree) {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        fs::create_dir_all(r.join("src/deep")).unwrap();
        fs::create_dir(r.join("Beta")).unwrap();
        fs::write(r.join("src/main.rs"), "").unwrap();
        fs::write(r.join("src/deep/x"), "").unwrap();
        fs::write(r.join("zeta"), "").unwrap();
        fs::write(r.join("Alpha"), "").unwrap();
        fs::write(r.join(".hid"), "").unwrap();
        let tree = Tree::new(r).unwrap();
        (t, tree)
    }

    fn names(t: &Tree) -> Vec<String> {
        t.rows()
            .iter()
            .map(|r| format!("{}{}", " ".repeat(r.depth), r.name))
            .collect()
    }

    #[test]
    fn dirs_first_case_insensitive_hidden_off() {
        let (_t, tr) = fixture();
        assert_eq!(names(&tr), ["Beta", "src", "Alpha", "zeta"]);
    }

    #[test]
    fn expand_collapse_toggle() {
        let (_t, mut tr) = fixture();
        let src = tr.root().join("src");
        tr.toggle(&src);
        assert_eq!(
            names(&tr),
            ["Beta", "src", " deep", " main.rs", "Alpha", "zeta"]
        );
        assert!(tr.rows()[1].open);
        tr.toggle(&src);
        assert_eq!(names(&tr), ["Beta", "src", "Alpha", "zeta"]);
        tr.expand(&tr.root().join("zeta")); // file: ignored
        assert_eq!(tr.rows().len(), 4);
    }

    #[test]
    fn hidden_toggle() {
        let (_t, mut tr) = fixture();
        tr.set_show_hidden(true);
        assert!(names(&tr).contains(&".hid".to_string()));
    }

    #[test]
    fn reveal_opens_ancestors() {
        let (_t, mut tr) = fixture();
        let f = tr.root().join("src/deep/x");
        tr.reveal(&f);
        assert!(names(&tr).contains(&"  x".to_string()));
        assert!(tr.is_open(&tr.root().join("src")) && tr.is_open(&tr.root().join("src/deep")));
    }

    #[test]
    fn refresh_keeps_open_dirs_and_sees_new_files() {
        let (_t, mut tr) = fixture();
        let src = tr.root().join("src");
        tr.expand(&src);
        fs::write(src.join("new.rs"), "").unwrap();
        tr.refresh();
        assert!(names(&tr).contains(&" new.rs".to_string()));
        fs::remove_dir_all(&src).unwrap();
        tr.refresh();
        assert!(!tr.is_open(&src));
        assert_eq!(names(&tr), ["Beta", "Alpha", "zeta"]);
    }

    #[test]
    fn ops_update_rows() {
        let (_t, mut tr) = fixture();
        let root = tr.root().to_path_buf();
        let p = tr.create(&root, "src/deep/new.txt").unwrap();
        assert!(names(&tr).contains(&"  new.txt".to_string()));
        let q = tr.rename(&p, &root.join("src/renamed.txt")).unwrap();
        assert!(names(&tr).contains(&" renamed.txt".to_string()));
        tr.copy(&q, &root.join("copy.txt")).unwrap();
        assert!(names(&tr).contains(&"copy.txt".to_string()));
        tr.delete(&q).unwrap();
        assert!(!names(&tr).contains(&" renamed.txt".to_string()));
        assert!(tr.create(&root, "../esc").is_err());
    }

    #[test]
    fn renamed_open_dir_stays_open() {
        let (_t, mut tr) = fixture();
        let root = tr.root().to_path_buf();
        tr.expand(&root.join("src"));
        tr.rename(&root.join("src"), &root.join("lib")).unwrap();
        assert!(tr.is_open(&root.join("lib")));
        assert!(!tr.is_open(&root.join("src")));
    }

    #[test]
    fn reveal_ignores_outside_and_normalizes() {
        let (_t, mut tr) = fixture();
        let root = tr.root().to_path_buf();
        tr.reveal(&root.join("src/../src/deep/x"));
        assert!(tr.is_open(&root.join("src/deep")));
        tr.reveal(&root.join("../elsewhere/x"));
        assert_eq!(tr.rows().len(), 7);
    }

    #[cfg(unix)]
    #[test]
    fn links_are_not_expandable() {
        let (_t, mut tr) = fixture();
        let root = tr.root().to_path_buf();
        std::os::unix::fs::symlink(root.join("src"), root.join("ln")).unwrap();
        tr.refresh();
        let row = tr.rows().into_iter().find(|r| r.name == "ln").unwrap();
        assert!(row.is_link && !row.is_dir);
        tr.expand(&root.join("ln"));
        assert!(!tr.is_open(&root.join("ln")));
    }

    #[test]
    fn rename_with_unnormalized_from_keeps_open() {
        let (_t, mut tr) = fixture();
        let root = tr.root().to_path_buf();
        tr.expand(&root.join("src"));
        tr.rename(&root.join("Beta/../src"), &root.join("lib"))
            .unwrap();
        assert!(tr.is_open(&root.join("lib")));
    }

    #[test]
    fn new_rejects_file() {
        let (_t, tr) = fixture();
        assert!(Tree::new(&tr.root().join("zeta")).is_err());
    }
}
