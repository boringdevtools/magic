//! The list below the "Open" bar: paths as they are typed, else recent and project files.

use std::path::{Path, PathBuf};

use vv::search::{self, WalkOpts};

/// Rows offered at most.
const MAX: usize = 50;
/// Files read from a project at most.
const WALK: usize = 20_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    File,
    Dir,
    /// Not there yet.
    New,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub path: PathBuf,
    pub kind: Kind,
}

/// Where typed paths start.
#[derive(Debug, Clone)]
pub struct Place {
    pub home: PathBuf,
    /// The directory of the open file, or where the editor was started.
    pub cwd: PathBuf,
}

impl Place {
    /// `~/x`, `/x` and `x` (from `cwd`) as a path.
    pub fn resolve(&self, typed: &str) -> PathBuf {
        let p = match typed.strip_prefix('~') {
            Some(rest) if rest.is_empty() || rest.starts_with('/') => {
                self.home.join(rest.trim_start_matches('/'))
            }
            _ => self.cwd.join(typed),
        };
        // `..` and `.` go; nothing on disk is asked.
        let mut out = PathBuf::new();
        for c in p.components() {
            match c {
                std::path::Component::ParentDir => {
                    out.pop();
                }
                std::path::Component::CurDir => {}
                c => out.push(c),
            }
        }
        out
    }

    /// Shown with `~` for the home directory.
    pub fn show(&self, p: &Path) -> String {
        match p.strip_prefix(&self.home) {
            Ok(r) if r.as_os_str().is_empty() => "~".into(),
            Ok(r) => format!("~/{}", r.display()),
            Err(_) => p.display().to_string(),
        }
    }

    /// Files of the project around `cwd`: its git repository, else the directory itself without
    /// its subdirectories (a home directory is not a project).
    pub fn project(&self) -> Vec<PathBuf> {
        let root = self.cwd.ancestors().find(|d| d.join(".git").exists());
        match root.filter(|r| *r != self.home && r.parent().is_some()) {
            Some(root) => search::walk(
                root,
                &WalkOpts {
                    max_entries: WALK,
                    ..WalkOpts::default()
                },
            ),
            None => list(&self.cwd, "")
                .into_iter()
                .filter(|e| e.kind == Kind::File)
                .map(|e| e.path)
                .collect(),
        }
    }
}

fn typed_path(q: &str) -> bool {
    ["/", "~", "./", "../"].iter().any(|s| q.starts_with(s))
}

/// Entries of `dir` whose name has `part` in it: those that start with it first, directories
/// before files, hidden ones only when asked for with a dot.
fn list(dir: &Path, part: &str) -> Vec<Entry> {
    let want = part.to_lowercase();
    let mut v: Vec<(bool, bool, String, Entry)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let path = e.ok()?.path();
            let name = path.file_name()?.to_str()?.to_lowercase();
            if !name.contains(&want) || (name.starts_with('.') && !want.starts_with('.')) {
                return None;
            }
            let dir = path.is_dir();
            let kind = if dir { Kind::Dir } else { Kind::File };
            Some((!name.starts_with(&want), !dir, name, Entry { path, kind }))
        })
        .collect();
    v.sort_by(|a, b| (a.0, a.1, &a.2).cmp(&(b.0, b.1, &b.2)));
    v.into_iter().map(|e| e.3).collect()
}

/// What the typed text `q` offers.
pub fn entries(q: &str, place: &Place, recents: &[PathBuf], project: &[PathBuf]) -> Vec<Entry> {
    let q = q.trim();
    let mut out: Vec<Entry> = if typed_path(q) {
        let (dir, part) = match q.rsplit_once('/') {
            Some((d, part)) => (place.resolve(&format!("{d}/")), part),
            None => (place.home.clone(), ""),
        };
        list(&dir, part)
    } else {
        let mut all: Vec<PathBuf> = recents.iter().filter(|p| p.is_file()).cloned().collect();
        let known: std::collections::HashSet<_> = all.iter().cloned().collect();
        all.extend(project.iter().filter(|p| !known.contains(*p)).cloned());
        search::files(&all, q)
            .into_iter()
            .map(|(_, i)| Entry {
                path: all[i].clone(),
                kind: Kind::File,
            })
            .collect()
    };
    out.truncate(MAX);
    let new = place.resolve(q);
    if !q.is_empty() && !q.ends_with('/') && q != "~" && !new.exists() {
        out.push(Entry {
            path: new,
            kind: Kind::New,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> (tempfile::TempDir, Place) {
        let d = tempfile::tempdir().unwrap();
        for f in [
            "repo/.git/HEAD",
            "repo/src/main.rs",
            "repo/src/deep/mod.rs",
            "repo/README.md",
            "home/Notes.md",
            "home/.zshrc",
            "home/n/x.txt",
        ] {
            let p = d.path().join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "x").unwrap();
        }
        let place = Place {
            home: d.path().join("home"),
            cwd: d.path().join("repo/src"),
        };
        (d, place)
    }

    fn names(place: &Place, q: &str, recents: &[PathBuf]) -> Vec<String> {
        entries(q, place, recents, &place.project())
            .iter()
            .map(|e| {
                let n = e
                    .path
                    .strip_prefix(place.home.parent().unwrap())
                    .unwrap()
                    .display()
                    .to_string();
                match e.kind {
                    Kind::File => n,
                    Kind::Dir => n + "/",
                    Kind::New => n + "+",
                }
            })
            .collect()
    }

    #[test]
    fn entries_table() {
        let (_d, place) = tree();
        let recents = [place.home.join("Notes.md"), place.home.join("gone.md")];
        let cases: &[(&str, &[&str])] = &[
            (
                "",
                &[
                    "home/Notes.md",
                    "repo/README.md",
                    "repo/src/deep/mod.rs",
                    "repo/src/main.rs",
                ],
            ),
            ("main", &["repo/src/main.rs", "repo/src/main+"]),
            ("~", &["home/n/", "home/Notes.md"]),
            ("~/N", &["home/n/", "home/Notes.md", "home/N+"]),
            ("~/.z", &["home/.zshrc", "home/.z+"]),
            ("~/Notes.md", &["home/Notes.md"]),
            ("../", &["repo/src/", "repo/README.md"]),
            ("./new/a.rs", &["repo/src/new/a.rs+"]),
        ];
        for (q, want) in cases {
            assert_eq!(names(&place, q, &recents), *want, "{q:?}");
        }
    }

    #[test]
    fn a_directory_without_git_is_read_one_level_deep() {
        let (d, mut place) = tree();
        place.cwd = place.home.clone();
        assert_eq!(names(&place, "", &[]), ["home/Notes.md"]);
        assert_eq!(place.show(&place.home.join("a/b")), "~/a/b");
        assert_eq!(place.show(&place.home), "~");
        assert_eq!(place.show(d.path()), d.path().display().to_string());
    }
}
