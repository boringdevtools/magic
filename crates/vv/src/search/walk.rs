use std::fs;
use std::path::{Path, PathBuf};

/// Folder names never walked.
const ALWAYS: [&str; 3] = [".git", "node_modules", "target"];

#[derive(Debug, Clone)]
pub struct WalkOpts {
    /// Include dot-names.
    pub hidden: bool,
    /// Entry cap (files only).
    pub max_entries: usize,
}

impl Default for WalkOpts {
    fn default() -> Self {
        Self {
            hidden: false,
            max_entries: 200_000,
        }
    }
}

struct Line {
    glob: String,
    dir_only: bool,
}

fn glob_match(pat: &str, name: &str) -> bool {
    let (p, n): (Vec<char>, Vec<char>) = (pat.chars().collect(), name.chars().collect());
    let (mut pi, mut ni, mut star, mut mark) = (0, 0, None, 0);
    while ni < n.len() {
        if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ni;
            pi += 1;
        } else if pi < p.len() && p[pi] == n[ni] {
            pi += 1;
            ni += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ni = mark;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

/// Name globs only: no `!`, `**` or inner `/`.
fn parse_ignore(text: &str) -> Vec<Line> {
    text.lines()
        .filter_map(|l| {
            let l = l.trim();
            if l.is_empty() || l.starts_with('#') || l.starts_with('!') || l.contains("**") {
                return None;
            }
            let dir_only = l.ends_with('/');
            let g = l.trim_end_matches('/').trim_start_matches('/');
            (!g.is_empty() && !g.contains('/')).then(|| Line {
                glob: g.to_string(),
                dir_only,
            })
        })
        .collect()
}

/// All files under `root` (sorted, absolute-as-given paths), skipping `.git`, `node_modules`,
/// `target`, hidden names (unless `opts.hidden`) and simple `.gitignore` lines. Symlinks are
/// not followed.
pub fn walk(root: &Path, opts: &WalkOpts) -> Vec<PathBuf> {
    let mut out = Vec::new();
    visit(root, opts, &[], &mut out);
    out.sort();
    out
}

fn visit(dir: &Path, opts: &WalkOpts, inherited: &[Line], out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut local = fs::read_to_string(dir.join(".gitignore"))
        .map(|t| parse_ignore(&t))
        .unwrap_or_default();
    local.extend(inherited.iter().map(|l| Line {
        glob: l.glob.clone(),
        dir_only: l.dir_only,
    }));
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        if out.len() >= opts.max_entries {
            return;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        let Ok(ft) = e.file_type() else { continue };
        let is_dir = ft.is_dir();
        if (!opts.hidden && name.starts_with('.'))
            || (is_dir && ALWAYS.contains(&name.as_str()))
            || local
                .iter()
                .any(|l| (is_dir || !l.dir_only) && glob_match(&l.glob, &name))
        {
            continue;
        }
        if is_dir {
            visit(&e.path(), opts, &local, out);
        } else if ft.is_file() {
            out.push(e.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(root: &Path, rel: &str) {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, "x").unwrap();
    }

    fn rels(root: &Path, v: Vec<PathBuf>) -> Vec<String> {
        v.iter()
            .map(|p| p.strip_prefix(root).unwrap().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn skips_always_hidden_and_ignored() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        for f in [
            "a.rs",
            "src/b.rs",
            ".git/config",
            "node_modules/x.js",
            "target/y",
            ".hidden",
            "log.txt",
            "build/o.bin",
            "src/keep.txt",
            "src/tmp.log",
        ] {
            touch(r, f);
        }
        fs::write(r.join(".gitignore"), "# c\n*.log\nbuild/\n!keep\n").unwrap();
        let got = rels(r, walk(r, &WalkOpts::default()));
        assert_eq!(got, ["a.rs", "log.txt", "src/b.rs", "src/keep.txt"]);
    }

    #[test]
    fn hidden_opt_and_cap() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        for f in [".h", "a", "b", ".git/x"] {
            touch(r, f);
        }
        let o = WalkOpts {
            hidden: true,
            ..Default::default()
        };
        assert_eq!(rels(r, walk(r, &o)), [".h", "a", "b"]);
        let o = WalkOpts {
            hidden: true,
            max_entries: 2,
        };
        assert_eq!(walk(r, &o).len(), 2);
    }

    #[test]
    fn nested_gitignore_applies_below() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        for f in ["s/a.tmp", "s/b.rs", "t/a.tmp"] {
            touch(r, f);
        }
        fs::write(r.join("s/.gitignore"), "*.tmp\n").unwrap();
        assert_eq!(
            rels(r, walk(r, &WalkOpts::default())),
            ["s/b.rs", "t/a.tmp"]
        );
    }

    #[test]
    fn glob() {
        assert!(glob_match("*.rs", "a.rs"));
        assert!(glob_match("a*c", "abbc"));
        assert!(!glob_match("*.rs", "a.rss"));
    }
}
