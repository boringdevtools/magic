//! `Repo` over the `git` binary.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::parse::{has_conflict_markers, parse_status};
use super::repo::{Change, Kind, Op, Push, Repo, Res, Side, Status, Sync};

const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

pub struct Git {
    pub root: PathBuf,
}

struct Out {
    ok: bool,
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

fn last_line(s: &str) -> Option<&str> {
    s.lines().map(str::trim).rfind(|l| !l.is_empty())
}

fn msg(o: &Out) -> String {
    last_line(&o.stderr)
        .or_else(|| last_line(&o.stdout))
        .unwrap_or("git failed")
        .to_string()
}

fn exec_in(dir: &Path, args: &[&str]) -> Res<Out> {
    let o = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_EDITOR", "true")
        .env("GIT_SEQUENCE_EDITOR", "true")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("git: {e}"))?;
    Ok(Out {
        ok: o.status.success(),
        code: o.status.code(),
        stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
    })
}

impl Git {
    pub fn open(dir: &Path) -> Res<Git> {
        let o = exec_in(dir, &["rev-parse", "--show-toplevel"])?;
        if !o.ok {
            return Err(msg(&o));
        }
        Ok(Git {
            root: PathBuf::from(o.stdout.trim()),
        })
    }

    fn exec(&self, args: &[&str]) -> Res<Out> {
        exec_in(&self.root, args)
    }

    fn run(&self, args: &[&str]) -> Res<String> {
        let o = self.exec(args)?;
        if o.ok { Ok(o.stdout) } else { Err(msg(&o)) }
    }

    fn has_head(&self) -> bool {
        self.exec(&["rev-parse", "--verify", "-q", "HEAD"])
            .is_ok_and(|o| o.ok)
    }

    fn base(&self) -> &'static str {
        if self.has_head() { "HEAD" } else { EMPTY_TREE }
    }

    fn has_remote(&self) -> Res<bool> {
        Ok(!self.run(&["remote"])?.trim().is_empty())
    }

    fn detect_op(&self) -> Res<Option<Op>> {
        let out = self.run(&[
            "rev-parse",
            "--git-path",
            "rebase-merge",
            "--git-path",
            "rebase-apply",
            "--git-path",
            "MERGE_HEAD",
        ])?;
        let p: Vec<PathBuf> = out.lines().map(|l| self.root.join(l)).collect();
        if p.len() == 3 {
            if p[0].is_dir() || p[1].is_dir() {
                return Ok(Some(Op::Rebase));
            }
            if p[2].exists() {
                return Ok(Some(Op::Merge));
            }
        }
        Ok(None)
    }

    fn conflicts(&self) -> Vec<String> {
        self.status()
            .map(|s| {
                s.changes
                    .into_iter()
                    .filter(|c| c.kind == Kind::Conflicted)
                    .map(|c| c.path)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Ok -> Clean; failure with conflicts -> Conflicts; else the error.
    fn after(&self, o: &Out) -> Res<Sync> {
        if o.ok {
            return Ok(Sync::Clean);
        }
        let c = self.conflicts();
        if c.is_empty() {
            Err(msg(o))
        } else {
            Ok(Sync::Conflicts(c))
        }
    }

    fn diff_text(&self, args: &[&str], ok_codes: &[i32]) -> Res<String> {
        let o = self.exec(args)?;
        if !o.code.is_some_and(|c| ok_codes.contains(&c)) {
            return Err(msg(&o));
        }
        if let Some(l) = o.stdout.lines().find(|l| l.starts_with("Binary files")) {
            return Ok(l.to_string());
        }
        Ok(o.stdout)
    }
}

fn remove_file(p: &Path) -> Res<()> {
    match std::fs::remove_file(p) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("{}: {e}", p.display())),
    }
}

impl Repo for Git {
    fn status(&self) -> Res<Status> {
        let o = self.run(&[
            "status",
            "--porcelain=v2",
            "--branch",
            "-z",
            "--untracked-files=all",
        ])?;
        let mut st = parse_status(o.as_bytes());
        st.op = self.detect_op()?;
        Ok(st)
    }

    fn diff(&self, c: &Change) -> Res<String> {
        let base = self.base();
        let p = c.path.as_str();
        match &c.kind {
            Kind::Untracked => self.diff_text(
                &["diff", "--no-index", "--no-color", "--", "/dev/null", p],
                &[0, 1],
            ),
            Kind::Conflicted => {
                let d = self.diff_text(&["diff", "--no-color", "--", p], &[0])?;
                if d.trim().is_empty() {
                    let b = std::fs::read(self.root.join(p)).map_err(|e| format!("{p}: {e}"))?;
                    Ok(String::from_utf8_lossy(&b).into_owned())
                } else {
                    Ok(d)
                }
            }
            Kind::Renamed { from } => self.diff_text(
                &["diff", base, "-M", "--no-color", "--", from.as_str(), p],
                &[0],
            ),
            _ => self.diff_text(&["diff", base, "--no-color", "--", p], &[0]),
        }
    }

    fn discard(&self, c: &Change) -> Res<()> {
        let p = c.path.as_str();
        match &c.kind {
            Kind::Untracked => remove_file(&self.root.join(p)),
            Kind::Added => {
                self.run(&["rm", "-f", "--cached", "--", p])?;
                remove_file(&self.root.join(p))
            }
            Kind::Renamed { from } => {
                self.run(&[
                    "restore",
                    "--source=HEAD",
                    "--staged",
                    "--worktree",
                    "--",
                    from.as_str(),
                ])?;
                self.run(&["rm", "-f", "--cached", "--ignore-unmatch", "--", p])?;
                remove_file(&self.root.join(p))
            }
            _ => self
                .run(&[
                    "restore",
                    "--source=HEAD",
                    "--staged",
                    "--worktree",
                    "--",
                    p,
                ])
                .map(|_| ()),
        }
    }

    fn discard_all(&self) -> Res<()> {
        if self.has_head() {
            self.run(&["reset", "--hard", "HEAD"])?;
        } else {
            self.run(&["rm", "-r", "-f", "--cached", "--ignore-unmatch", "-q", "."])?;
        }
        self.run(&["clean", "-fd"])?;
        Ok(())
    }

    fn fetch(&self) -> Res<()> {
        if !self.has_remote()? {
            return Ok(());
        }
        self.run(&["fetch", "--prune"]).map(|_| ())
    }

    fn commit_push(&self, m: &str) -> Res<Push> {
        self.run(&["add", "-A"])?;
        self.run(&["commit", "-m", m])?;
        self.push()
    }

    fn push(&self) -> Res<Push> {
        if !self.has_remote()? {
            return Ok(Push::NoRemote);
        }
        let st = self.status()?;
        let o = if st.upstream.is_some() {
            self.exec(&["push"])?
        } else {
            let b = st.branch.ok_or("detached HEAD: cannot push")?;
            self.exec(&["push", "-u", "origin", b.as_str()])?
        };
        if o.ok {
            return Ok(Push::Pushed);
        }
        let e = o.stderr.to_lowercase();
        if e.contains("[rejected]") || e.contains("non-fast-forward") || e.contains("fetch first") {
            return Ok(Push::Rejected);
        }
        Err(msg(&o))
    }

    fn sync(&self) -> Res<Sync> {
        let o = self.exec(&["pull", "--rebase", "--autostash"])?;
        self.after(&o)
    }

    fn resolve(&self, path: &str, side: Side) -> Res<()> {
        let flag = match (self.detect_op()?, side) {
            (None, _) => return Err("no rebase or merge in progress".into()),
            (Some(Op::Rebase), Side::Mine) | (Some(Op::Merge), Side::Remote) => "--theirs",
            _ => "--ours",
        };
        let o = self.exec(&["checkout", flag, "--", path])?;
        if !o.ok {
            if o.stderr.contains("does not have") {
                return self.run(&["rm", "-f", "--", path]).map(|_| ());
            }
            return Err(msg(&o));
        }
        self.run(&["add", "--", path]).map(|_| ())
    }

    fn mark_resolved(&self, path: &str) -> Res<()> {
        match std::fs::read(self.root.join(path)) {
            Ok(b) => {
                if has_conflict_markers(&String::from_utf8_lossy(&b)) {
                    return Err(format!("conflict markers remain in {path}"));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{path}: {e}")),
        }
        self.run(&["add", "-A", "--", path]).map(|_| ())
    }

    fn continue_op(&self) -> Res<Sync> {
        let op = self.detect_op()?.ok_or("no rebase or merge in progress")?;
        let o = match op {
            Op::Rebase => self.exec(&["-c", "core.editor=true", "rebase", "--continue"])?,
            Op::Merge => self.exec(&["commit", "--no-edit"])?,
        };
        if o.ok {
            return Ok(Sync::Clean);
        }
        let c = self.conflicts();
        if !c.is_empty() {
            return Ok(Sync::Conflicts(c));
        }
        let t = format!("{}{}", o.stderr, o.stdout).to_lowercase();
        let empty = [
            "nothing to commit",
            "now empty",
            "no changes - did you forget",
            "nothing left to stage",
        ]
        .iter()
        .any(|p| t.contains(p));
        if op == Op::Rebase && empty {
            let s = self.exec(&["-c", "core.editor=true", "rebase", "--skip"])?;
            return self.after(&s);
        }
        Err(msg(&o))
    }

    fn abort_op(&self) -> Res<()> {
        match self.detect_op()? {
            Some(Op::Rebase) => self.run(&["rebase", "--abort"]).map(|_| ()),
            Some(Op::Merge) => self.run(&["merge", "--abort"]).map(|_| ()),
            None => Err("no rebase or merge in progress".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn have_git() -> bool {
        Command::new("git")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        let o = exec_in(dir, args).unwrap();
        assert!(o.ok, "git {args:?} failed: {}", o.stderr);
        o.stdout
    }

    fn init(dir: &Path) {
        fs::create_dir_all(dir).unwrap();
        git(dir, &["init", "-q", "-b", "main"]);
        cfg(dir);
    }

    fn cfg(dir: &Path) {
        git(dir, &["config", "user.name", "t"]);
        git(dir, &["config", "user.email", "t@t"]);
        git(dir, &["config", "commit.gpgsign", "false"]);
        git(dir, &["config", "init.defaultBranch", "main"]);
        git(dir, &["config", "pull.rebase", "false"]);
    }

    fn commit_all(dir: &Path, m: &str) {
        git(dir, &["add", "-A"]);
        git(dir, &["commit", "-q", "-m", m]);
    }

    struct Env {
        _t: tempfile::TempDir,
        remote: PathBuf,
        a: Git,
        b: Git,
    }

    fn setup() -> Option<Env> {
        if !have_git() {
            return None;
        }
        let t = tempfile::tempdir().unwrap();
        let remote = t.path().join("remote.git");
        fs::create_dir_all(&remote).unwrap();
        git(&remote, &["init", "-q", "--bare", "-b", "main"]);
        let a = t.path().join("a");
        init(&a);
        fs::write(a.join("base.txt"), "one\ntwo\nthree\n").unwrap();
        fs::write(a.join("del.txt"), "delete me\nline\nline2\n").unwrap();
        fs::write(a.join("ren.txt"), "rename me\nline\nline2\nline3\n").unwrap();
        fs::write(a.join(".gitignore"), "*.log\n").unwrap();
        commit_all(&a, "base");
        git(&a, &["remote", "add", "origin", remote.to_str().unwrap()]);
        git(&a, &["push", "-q", "-u", "origin", "main"]);
        let b = t.path().join("b");
        git(
            t.path(),
            &["clone", "-q", remote.to_str().unwrap(), b.to_str().unwrap()],
        );
        cfg(&b);
        Some(Env {
            remote,
            a: Git::open(&a).unwrap(),
            b: Git::open(&b).unwrap(),
            _t: t,
        })
    }

    fn find(g: &Git, p: &str) -> Change {
        g.status()
            .unwrap()
            .changes
            .into_iter()
            .find(|c| c.path == p)
            .unwrap_or_else(|| panic!("no change for {p}"))
    }

    fn read(g: &Git, p: &str) -> String {
        fs::read_to_string(g.root.join(p)).unwrap()
    }

    /// B pushes a change to base.txt; A commits another one (not pushed).
    fn diverge(e: &Env) {
        fs::write(e.b.root.join("base.txt"), "one\nREMOTE\nthree\n").unwrap();
        assert_eq!(e.b.commit_push("remote").unwrap(), Push::Pushed);
        fs::write(e.a.root.join("base.txt"), "one\nMINE\nthree\n").unwrap();
        assert_eq!(e.a.commit_push("mine").unwrap(), Push::Rejected);
    }

    #[test]
    fn open_outside_repo_errs() {
        if !have_git() {
            return;
        }
        let t = tempfile::tempdir().unwrap();
        assert!(Git::open(t.path()).is_err());
    }

    #[test]
    fn status_kinds() {
        let Some(e) = setup() else { return };
        let r = &e.a.root;
        fs::write(r.join("base.txt"), "one\nchanged\nthree\n").unwrap();
        fs::write(r.join("new.rs"), "fn main() {}\n").unwrap();
        git(r, &["add", "new.rs"]);
        fs::remove_file(r.join("del.txt")).unwrap();
        git(r, &["mv", "ren.txt", "ren2.txt"]);
        fs::create_dir_all(r.join("sub/dir")).unwrap();
        fs::write(r.join("sub/dir/u.txt"), "u\n").unwrap();
        fs::write(r.join("x.log"), "ignored\n").unwrap();
        let st = e.a.status().unwrap();
        assert_eq!(st.branch.as_deref(), Some("main"));
        assert_eq!(st.upstream.as_deref(), Some("origin/main"));
        assert_eq!(st.op, None);
        let k = |p: &str| find(&e.a, p).kind;
        assert_eq!(k("base.txt"), Kind::Modified);
        assert_eq!(k("new.rs"), Kind::Added);
        assert_eq!(k("del.txt"), Kind::Deleted);
        assert_eq!(
            k("ren2.txt"),
            Kind::Renamed {
                from: "ren.txt".into()
            }
        );
        assert_eq!(k("sub/dir/u.txt"), Kind::Untracked);
        assert_eq!(st.changes.len(), 5);
    }

    #[test]
    fn status_ahead_behind() {
        let Some(e) = setup() else { return };
        fs::write(e.a.root.join("a.txt"), "a\n").unwrap();
        commit_all(&e.a.root, "a");
        fs::write(e.b.root.join("b.txt"), "b\n").unwrap();
        e.b.commit_push("b").unwrap();
        e.a.fetch().unwrap();
        let st = e.a.status().unwrap();
        assert_eq!((st.ahead, st.behind), (1, 1));
    }

    #[test]
    fn diffs() {
        let Some(e) = setup() else { return };
        let r = &e.a.root;
        fs::write(r.join("base.txt"), "one\nchanged\nthree\n").unwrap();
        fs::write(r.join("u.txt"), "hello\n").unwrap();
        fs::write(r.join("bin.dat"), b"\0\x01\x02\0").unwrap();
        git(r, &["mv", "ren.txt", "ren2.txt"]);
        let d = e.a.diff(&find(&e.a, "base.txt")).unwrap();
        assert!(d.contains("+changed") && d.contains("-two"), "{d}");
        let d = e.a.diff(&find(&e.a, "u.txt")).unwrap();
        assert!(d.contains("+hello"), "{d}");
        let d = e.a.diff(&find(&e.a, "bin.dat")).unwrap();
        assert!(d.starts_with("Binary files") && !d.contains('\n'), "{d}");
        let d = e.a.diff(&find(&e.a, "ren2.txt")).unwrap();
        assert!(d.contains("rename"), "{d}");
    }

    #[test]
    fn diff_unborn_head() {
        if !have_git() {
            return;
        }
        let t = tempfile::tempdir().unwrap();
        init(t.path());
        let g = Git::open(t.path()).unwrap();
        fs::write(t.path().join("f.txt"), "hi\n").unwrap();
        git(t.path(), &["add", "f.txt"]);
        let d = g.diff(&find(&g, "f.txt")).unwrap();
        assert!(d.contains("+hi"), "{d}");
        g.discard_all().unwrap();
        assert!(g.status().unwrap().changes.is_empty());
    }

    #[test]
    fn discard_each_kind() {
        let Some(e) = setup() else { return };
        let r = &e.a.root;
        fs::write(r.join("base.txt"), "x\n").unwrap();
        fs::write(r.join("new.rs"), "n\n").unwrap();
        git(r, &["add", "new.rs"]);
        fs::remove_file(r.join("del.txt")).unwrap();
        git(r, &["mv", "ren.txt", "ren2.txt"]);
        fs::write(r.join("u.txt"), "u\n").unwrap();
        for p in ["base.txt", "new.rs", "del.txt", "ren2.txt", "u.txt"] {
            e.a.discard(&find(&e.a, p)).unwrap();
        }
        assert!(e.a.status().unwrap().changes.is_empty());
        assert_eq!(read(&e.a, "base.txt"), "one\ntwo\nthree\n");
        assert!(r.join("del.txt").exists() && r.join("ren.txt").exists());
        assert!(!r.join("new.rs").exists() && !r.join("ren2.txt").exists());
        assert!(!r.join("u.txt").exists());
    }

    #[test]
    fn discard_all_keeps_ignored() {
        let Some(e) = setup() else { return };
        let r = &e.a.root;
        fs::write(r.join("base.txt"), "x\n").unwrap();
        fs::write(r.join("u.txt"), "u\n").unwrap();
        fs::write(r.join("keep.log"), "k\n").unwrap();
        e.a.discard_all().unwrap();
        assert!(e.a.status().unwrap().changes.is_empty());
        assert_eq!(read(&e.a, "base.txt"), "one\ntwo\nthree\n");
        assert!(r.join("keep.log").exists());
    }

    #[test]
    fn commit_push_sets_upstream() {
        let Some(e) = setup() else { return };
        let r = &e.a.root;
        git(r, &["checkout", "-q", "-b", "feature"]);
        assert!(e.a.commit_push("nothing").is_err());
        fs::write(r.join("f.txt"), "f\n").unwrap();
        assert_eq!(e.a.commit_push("add f").unwrap(), Push::Pushed);
        assert_eq!(
            e.a.status().unwrap().upstream.as_deref(),
            Some("origin/feature")
        );
        git(&e.remote, &["rev-parse", "--verify", "feature"]);
    }

    #[test]
    fn rejected_then_sync_clean_then_push() {
        let Some(e) = setup() else { return };
        fs::write(e.b.root.join("b.txt"), "b\n").unwrap();
        assert_eq!(e.b.commit_push("b").unwrap(), Push::Pushed);
        fs::write(e.a.root.join("a.txt"), "a\n").unwrap();
        assert_eq!(e.a.commit_push("a").unwrap(), Push::Rejected);
        assert_eq!(e.a.sync().unwrap(), Sync::Clean);
        assert_eq!(e.a.push().unwrap(), Push::Pushed);
        assert!(e.a.root.join("b.txt").exists());
    }

    #[test]
    fn rebase_conflict_mine() {
        let Some(e) = setup() else { return };
        diverge(&e);
        assert_eq!(
            e.a.sync().unwrap(),
            Sync::Conflicts(vec!["base.txt".into()])
        );
        let st = e.a.status().unwrap();
        assert_eq!(st.op, Some(Op::Rebase));
        let c = find(&e.a, "base.txt");
        assert_eq!(c.kind, Kind::Conflicted);
        assert!(!e.a.diff(&c).unwrap().is_empty());
        e.a.resolve("base.txt", Side::Mine).unwrap();
        assert_eq!(read(&e.a, "base.txt"), "one\nMINE\nthree\n");
        assert_eq!(e.a.continue_op().unwrap(), Sync::Clean);
        assert_eq!(e.a.status().unwrap().op, None);
        assert_eq!(e.a.push().unwrap(), Push::Pushed);
        let shown = git(&e.remote, &["show", "main:base.txt"]);
        assert_eq!(shown, "one\nMINE\nthree\n");
    }

    #[test]
    fn rebase_conflict_remote_skips_empty_commit() {
        let Some(e) = setup() else { return };
        diverge(&e);
        e.a.sync().unwrap();
        e.a.resolve("base.txt", Side::Remote).unwrap();
        assert_eq!(read(&e.a, "base.txt"), "one\nREMOTE\nthree\n");
        assert_eq!(e.a.continue_op().unwrap(), Sync::Clean);
        let st = e.a.status().unwrap();
        assert_eq!((st.op, st.ahead, st.behind), (None, 0, 0));
    }

    #[test]
    fn mark_resolved_refuses_markers() {
        let Some(e) = setup() else { return };
        diverge(&e);
        e.a.sync().unwrap();
        let err = e.a.mark_resolved("base.txt").unwrap_err();
        assert!(err.contains("conflict markers remain in base.txt"), "{err}");
        fs::write(e.a.root.join("base.txt"), "one\nBOTH\nthree\n").unwrap();
        e.a.mark_resolved("base.txt").unwrap();
        assert_eq!(e.a.continue_op().unwrap(), Sync::Clean);
        assert_eq!(e.a.push().unwrap(), Push::Pushed);
        assert_eq!(
            git(&e.remote, &["show", "main:base.txt"]),
            "one\nBOTH\nthree\n"
        );
    }

    #[test]
    fn abort_restores() {
        let Some(e) = setup() else { return };
        diverge(&e);
        e.a.sync().unwrap();
        e.a.abort_op().unwrap();
        let st = e.a.status().unwrap();
        assert_eq!((st.op, st.ahead), (None, 1));
        assert_eq!(read(&e.a, "base.txt"), "one\nMINE\nthree\n");
        assert!(e.a.abort_op().is_err());
    }

    fn merge_conflict(e: &Env) {
        diverge(e);
        let o = e.a.exec(&["pull", "--no-rebase", "--no-edit"]).unwrap();
        assert!(!o.ok);
        assert_eq!(e.a.status().unwrap().op, Some(Op::Merge));
    }

    #[test]
    fn merge_conflict_sides() {
        let Some(e) = setup() else { return };
        merge_conflict(&e);
        e.a.resolve("base.txt", Side::Mine).unwrap();
        assert_eq!(read(&e.a, "base.txt"), "one\nMINE\nthree\n");
        assert_eq!(e.a.continue_op().unwrap(), Sync::Clean);
        assert_eq!(e.a.status().unwrap().op, None);
        assert_eq!(e.a.push().unwrap(), Push::Pushed);

        let Some(e) = setup() else { return };
        merge_conflict(&e);
        e.a.resolve("base.txt", Side::Remote).unwrap();
        assert_eq!(read(&e.a, "base.txt"), "one\nREMOTE\nthree\n");
        assert_eq!(e.a.continue_op().unwrap(), Sync::Clean);
        e.a.abort_op().unwrap_err();
    }

    #[test]
    fn merge_abort() {
        let Some(e) = setup() else { return };
        merge_conflict(&e);
        e.a.abort_op().unwrap();
        assert_eq!(e.a.status().unwrap().op, None);
        assert_eq!(read(&e.a, "base.txt"), "one\nMINE\nthree\n");
    }

    #[test]
    fn no_remote() {
        if !have_git() {
            return;
        }
        let t = tempfile::tempdir().unwrap();
        init(t.path());
        let g = Git::open(t.path()).unwrap();
        fs::write(t.path().join("f.txt"), "f\n").unwrap();
        assert_eq!(g.commit_push("first").unwrap(), Push::NoRemote);
        g.fetch().unwrap();
        assert_eq!(g.push().unwrap(), Push::NoRemote);
    }
}
