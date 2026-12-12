//! Paths, PATH scan, git refs/subcommands (T8).
use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const GIT_SUBCOMMANDS: &[&str] = &[
    "add",
    "bisect",
    "branch",
    "checkout",
    "cherry-pick",
    "clone",
    "commit",
    "diff",
    "fetch",
    "log",
    "merge",
    "mv",
    "pull",
    "push",
    "rebase",
    "reset",
    "restore",
    "revert",
    "rm",
    "show",
    "stash",
    "status",
    "switch",
    "tag",
    "worktree",
];
/// Subcommands whose argument is a ref.
pub const GIT_REF_CMDS: &[&str] = &[
    "checkout",
    "switch",
    "merge",
    "rebase",
    "branch",
    "cherry-pick",
    "log",
    "show",
    "reset",
    "revert",
    "diff",
    "tag",
];

/// Path entry as the user would type it (`dir/` part as typed, `~` kept).
#[derive(Debug, PartialEq, Clone)]
pub struct PathCand {
    pub value: String,
    pub dir: bool,
}

/// Entries matching `value` (an unquoted partial path). `~/` lists `home`; hidden files only for a `.` prefix.
pub fn paths(value: &str, base: &Path, home: Option<&Path>, dirs_only: bool) -> Vec<PathCand> {
    if value == "~" {
        return vec![PathCand {
            value: "~/".into(),
            dir: true,
        }];
    }
    let (dir_part, prefix) = match value.rfind('/') {
        Some(i) => (&value[..=i], &value[i + 1..]),
        None => ("", value),
    };
    let list = if let Some(rest) = dir_part.strip_prefix("~/") {
        match home {
            Some(h) => h.join(rest),
            None => return vec![],
        }
    } else if dir_part.starts_with('/') {
        PathBuf::from(dir_part)
    } else {
        base.join(dir_part)
    };
    let Ok(rd) = std::fs::read_dir(&list) else {
        return vec![];
    };
    let mut out = vec![];
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !name.starts_with(prefix) || (name.starts_with('.') && !prefix.starts_with('.')) {
            continue;
        }
        let dir = match e.file_type() {
            Ok(t) if t.is_dir() => true,
            Ok(t) if t.is_symlink() => e.path().is_dir(),
            _ => false,
        };
        if dirs_only && !dir {
            continue;
        }
        out.push(PathCand {
            value: format!("{dir_part}{name}{}", if dir { "/" } else { "" }),
            dir,
        });
    }
    out.sort_by(|a, b| a.value.cmp(&b.value));
    out
}

/// Names of executables in `dirs` (deduped, sorted).
pub fn scan_path(dirs: &[PathBuf]) -> Vec<String> {
    let mut set = BTreeSet::new();
    for d in dirs {
        let Ok(rd) = std::fs::read_dir(d) else {
            continue;
        };
        for e in rd.flatten() {
            let exec = match e.file_type() {
                Ok(t) if t.is_file() => e.metadata().map(|m| m.permissions().mode() & 0o111 != 0),
                Ok(t) if t.is_symlink() => std::fs::metadata(e.path())
                    .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0),
                _ => continue,
            };
            if exec.unwrap_or(false) {
                set.insert(e.file_name().to_string_lossy().into_owned());
            }
        }
    }
    set.into_iter().collect()
}

/// Command names starting with `prefix` from aliases/fns/builtins (`locals`) and the PATH scan.
pub fn commands(prefix: &str, locals: &[String], path: &[String]) -> Vec<String> {
    let set: BTreeSet<&String> = locals
        .iter()
        .chain(path.iter())
        .filter(|n| n.starts_with(prefix))
        .collect();
    set.into_iter().cloned().collect()
}

pub fn git_subcommands(prefix: &str) -> Vec<String> {
    GIT_SUBCOMMANDS
        .iter()
        .filter(|s| s.starts_with(prefix))
        .map(|s| s.to_string())
        .collect()
}

/// Branches, tags and remote branches of the repo at `cwd`, filtered by prefix.
pub fn git_refs(cwd: &Path, prefix: &str) -> Vec<String> {
    let out = Command::new("git")
        .args([
            "for-each-ref",
            "--format=%(refname:short)",
            "refs/heads",
            "refs/tags",
            "refs/remotes",
        ])
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    let Ok(out) = out else { return vec![] };
    let set: BTreeSet<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| l.starts_with(prefix) && !l.ends_with("/HEAD"))
        .map(String::from)
        .collect();
    set.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tree() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir_all(d.path().join("src/my dir")).unwrap();
        fs::write(d.path().join("src/main.rs"), "").unwrap();
        fs::write(d.path().join("src/.hid"), "").unwrap();
        d
    }

    #[test]
    fn path_listing() {
        let d = tree();
        let v: Vec<_> = paths("src/m", d.path(), None, false)
            .into_iter()
            .map(|c| (c.value, c.dir))
            .collect();
        assert_eq!(
            v,
            vec![
                ("src/main.rs".to_string(), false),
                ("src/my dir/".to_string(), true)
            ]
        );
        assert_eq!(paths("src/", d.path(), None, true).len(), 1);
        assert_eq!(paths("src/", d.path(), None, false).len(), 2);
        assert_eq!(paths("src/.", d.path(), None, false)[0].value, "src/.hid");
        assert!(paths("nope/x", d.path(), None, false).is_empty());
    }

    #[test]
    fn tilde_kept() {
        let d = tree();
        let v = paths("~/src/ma", Path::new("/"), Some(d.path()), false);
        assert_eq!(v[0].value, "~/src/main.rs");
        assert_eq!(
            paths("~", Path::new("/"), Some(d.path()), false)[0].value,
            "~/"
        );
    }

    #[test]
    fn command_names() {
        let l = vec!["ll".to_string(), "ls".to_string(), "cd".into()];
        let p = vec!["ls".to_string(), "lsof".into(), "cat".into()];
        assert_eq!(commands("l", &l, &p), vec!["ll", "ls", "lsof"]);
    }

    #[test]
    fn scan_perf() {
        let d = tempfile::tempdir().unwrap();
        for i in 0..2000 {
            let p = d.path().join(format!("tool{i}"));
            fs::write(&p, "").unwrap();
            fs::set_permissions(
                &p,
                fs::Permissions::from_mode(if i % 10 == 0 { 0o644 } else { 0o755 }),
            )
            .unwrap();
        }
        let t = std::time::Instant::now();
        let v = scan_path(&[d.path().to_path_buf(), d.path().to_path_buf()]);
        let el = t.elapsed();
        eprintln!("scan_path 2000 entries: {el:?}");
        assert_eq!(v.len(), 1800);
        assert!(el < std::time::Duration::from_millis(20));
    }

    #[test]
    fn git_lists() {
        assert_eq!(git_subcommands("ch"), vec!["checkout", "cherry-pick"]);
        let d = tempfile::tempdir().unwrap();
        let g = |a: &[&str]| {
            let s = Command::new("git")
                .args([
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@t",
                    "-c",
                    "init.defaultBranch=main",
                ])
                .args(a)
                .current_dir(d.path())
                .output()
                .unwrap();
            assert!(s.status.success(), "{a:?}");
        };
        g(&["init", "-q"]);
        g(&["commit", "-q", "--allow-empty", "-m", "x"]);
        g(&["branch", "feat/a"]);
        g(&["branch", "fix/b"]);
        g(&["tag", "v1"]);
        assert_eq!(git_refs(d.path(), "f"), vec!["feat/a", "fix/b"]);
        assert_eq!(git_refs(d.path(), "v"), vec!["v1"]);
        assert!(git_refs(Path::new("/nonexistent-dir-x"), "").is_empty());
    }
}
