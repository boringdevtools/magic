//! Git part of the prompt (T7): pure `head` / `parse_porcelain_v2`, sync `.git` lookup, async worker.
use crate::editor::Msg;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

/// Counts from `git status --porcelain=v2 --branch`; `upstream` = a `# branch.ab` line was present.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitCounts {
    pub upstream: bool,
    pub ahead: u32,
    pub behind: u32,
    pub staged: u32,
    pub modified: u32,
    pub conflict: u32,
    pub untracked: u32,
}

impl GitCounts {
    /// `⇡2 ⇣1 +2 !1 =1 ?2`, zero counts left out.
    pub fn text(&self) -> String {
        let items = [
            ("⇡", self.ahead),
            ("⇣", self.behind),
            ("+", self.staged),
            ("!", self.modified),
            ("=", self.conflict),
            ("?", self.untracked),
        ];
        let v: Vec<String> = items
            .iter()
            .filter(|(_, n)| *n > 0)
            .map(|(s, n)| format!("{s}{n}"))
            .collect();
        v.join(" ")
    }
}

/// Branch text from the content of `.git/HEAD`: `ref: refs/heads/x` → `x`, a 40-hex id → 7 chars.
pub fn head(text: &str) -> Option<String> {
    let t = text.trim();
    if let Some(r) = t.strip_prefix("ref:") {
        let r = r.trim();
        return Some(r.strip_prefix("refs/heads/").unwrap_or(r).to_string());
    }
    if t.len() >= 40 && t.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Some(t[..7].to_string());
    }
    None
}

/// Parse `git status --porcelain=v2 --branch` output. Empty output → default counts.
pub fn parse_porcelain_v2(out: &str) -> GitCounts {
    let mut c = GitCounts::default();
    for l in out.lines() {
        if let Some(r) = l.strip_prefix("# branch.ab ") {
            let mut it = r.split_whitespace();
            let n = |s: Option<&str>, p: char| {
                s.and_then(|s| s.strip_prefix(p))
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0)
            };
            c.upstream = true;
            c.ahead = n(it.next(), '+');
            c.behind = n(it.next(), '-');
        } else if l.starts_with("1 ") || l.starts_with("2 ") {
            let mut xy = l[2..].chars();
            if xy.next().is_some_and(|x| x != '.') {
                c.staged += 1;
            }
            if xy.next().is_some_and(|y| y != '.') {
                c.modified += 1;
            }
        } else if l.starts_with("u ") {
            c.conflict += 1;
        } else if l.starts_with("? ") {
            c.untracked += 1;
        }
    }
    c
}

/// The git dir for `cwd`: walks up to a `.git` directory, or follows a `.git` file (`gitdir: …`).
pub fn find_git_dir(cwd: &Path) -> Option<PathBuf> {
    for d in cwd.ancestors() {
        let g = d.join(".git");
        if g.is_dir() {
            return Some(g);
        }
        if g.is_file() {
            let t = std::fs::read_to_string(&g).ok()?;
            let p = Path::new(t.lines().next()?.strip_prefix("gitdir:")?.trim());
            return Some(if p.is_absolute() {
                p.to_path_buf()
            } else {
                d.join(p)
            });
        }
    }
    None
}

/// Sync part: branch name for `cwd` (no process), `None` outside a repository.
pub fn branch(cwd: &Path) -> Option<String> {
    head(&std::fs::read_to_string(find_git_dir(cwd)?.join("HEAD")).ok()?)
}

pub struct Request {
    pub generation: u64,
    pub cwd: PathBuf,
}

/// Run `program -C cwd status …` for at most `timeout`; `None` on failure or timeout.
fn status(program: &str, cwd: &Path, timeout: Duration) -> Option<GitCounts> {
    let mut child = Command::new(program)
        .args(["status", "--porcelain=v2", "--branch"])
        .current_dir(cwd)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut so = child.stdout.take()?;
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let mut s = String::new();
        let _ = so.read_to_string(&mut s);
        let _ = tx.send(s);
    });
    let Ok(out) = rx.recv_timeout(timeout) else {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    };
    // stdout closed: git is exiting (or closed it early; a stuck one is bounded by the pipe EOF).
    child
        .wait()
        .ok()?
        .success()
        .then(|| parse_porcelain_v2(&out))
}

/// Spawn the worker: one request per prompt, newest wins (older queued ones are dropped), answers
/// `Msg::Git` with the request's generation; a slow or failing `git` sends nothing.
pub fn spawn_worker(program: &str, timeout_ms: u64, out: Sender<Msg>) -> Sender<Request> {
    let (tx, rx): (Sender<Request>, Receiver<Request>) = channel();
    let program = program.to_string();
    std::thread::spawn(move || {
        while let Ok(mut req) = rx.recv() {
            while let Ok(newer) = rx.try_recv() {
                req = newer;
            }
            if let Some(counts) = status(&program, &req.cwd, Duration::from_millis(timeout_ms)) {
                let _ = out.send(Msg::Git {
                    generation: req.generation,
                    counts,
                });
            }
        }
    });
    tx
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::RecvTimeoutError;

    #[test]
    fn head_forms() {
        assert_eq!(head("ref: refs/heads/feat/x\n").as_deref(), Some("feat/x"));
        let h = "0123456789abcdef0123456789abcdef01234567\n";
        assert_eq!(head(h).as_deref(), Some("0123456"));
        assert_eq!(head("garbage"), None);
    }

    #[test]
    fn gitdir_file_followed() {
        let d = tempfile::tempdir().unwrap();
        let wt = d.path().join(".git/worktrees/w");
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(wt.join("HEAD"), "ref: refs/heads/wt\n").unwrap();
        let w = d.path().join("w/sub");
        std::fs::create_dir_all(&w).unwrap();
        std::fs::write(d.path().join("w/.git"), "gitdir: ../.git/worktrees/w\n").unwrap();
        assert_eq!(branch(&w).as_deref(), Some("wt"));
        assert_eq!(branch(Path::new("/")), None);
    }

    #[test]
    fn porcelain() {
        let out = "# branch.oid abc\n# branch.head main\n# branch.upstream o/main\n# branch.ab +2 -1\n\
1 M. N... 100644 100644 100644 a b f1\n1 M. N... 100644 100644 100644 a b f2\n\
1 .M N... 100644 100644 100644 a b f3\nu UU N... 1 2 3 4 a b c f4\n? x\n? y\n";
        let c = parse_porcelain_v2(out);
        assert_eq!(c.text(), "⇡2 ⇣1 +2 !1 =1 ?2");
        let c = parse_porcelain_v2("# branch.head main\n? x\n");
        assert!(!c.upstream);
        assert_eq!(c.text(), "?1");
        assert_eq!(parse_porcelain_v2("").text(), "");
    }

    fn git_ok() -> bool {
        Command::new("git").arg("--version").output().is_ok()
    }

    #[test]
    fn worker_answers_with_generation() {
        if !git_ok() {
            eprintln!("skip: git absent");
            return;
        }
        let d = tempfile::tempdir().unwrap();
        assert!(
            Command::new("git")
                .arg("init")
                .arg("-q")
                .arg(d.path())
                .status()
                .unwrap()
                .success()
        );
        std::fs::write(d.path().join("f"), "x").unwrap();
        let (mtx, mrx) = channel();
        let tx = spawn_worker("git", 5000, mtx);
        tx.send(Request {
            generation: 3,
            cwd: d.path().to_path_buf(),
        })
        .unwrap();
        match mrx.recv_timeout(Duration::from_secs(5)).unwrap() {
            Msg::Git { generation, counts } => {
                assert_eq!(generation, 3);
                assert_eq!(counts.text(), "?1");
            }
            _ => panic!("not git"),
        }
    }

    #[test]
    fn slow_git_dropped_worker_survives() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let stub = d.path().join("slowgit");
        std::fs::write(&stub, "#!/bin/sh\nexec sleep 1\n").unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (mtx, mrx) = channel();
        let tx = spawn_worker(stub.to_str().unwrap(), 200, mtx);
        tx.send(Request {
            generation: 1,
            cwd: d.path().to_path_buf(),
        })
        .unwrap();
        assert!(matches!(
            mrx.recv_timeout(Duration::from_millis(500)),
            Err(RecvTimeoutError::Timeout)
        ));
        // still alive: a second request is processed (and also dropped), channel not closed
        tx.send(Request {
            generation: 2,
            cwd: d.path().to_path_buf(),
        })
        .unwrap();
        assert!(matches!(
            mrx.recv_timeout(Duration::from_millis(500)),
            Err(RecvTimeoutError::Timeout)
        ));
    }
}
