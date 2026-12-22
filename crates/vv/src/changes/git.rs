//! `Repo` over the `git` binary.

use std::cell::Cell;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::parse::{has_conflict_markers, parse_status};
use super::repo::{Blame, Change, Kind, Op, Push, Repo, Res, Side, Status, Sync};

const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

/// `GIT_SSH_COMMAND` for a git that must never prompt on the tty, unless the user already
/// chose an ssh (`configured` = `core.sshCommand` is set).
fn default_ssh(has_env: impl Fn(&str) -> bool, configured: bool) -> Option<&'static str> {
    let chosen = configured || has_env("GIT_SSH_COMMAND") || has_env("GIT_SSH");
    (!chosen).then_some("ssh -oBatchMode=yes")
}

thread_local! {
    static SSH: Cell<Option<&'static str>> = const { Cell::new(None) };
}

/// For the rest of this thread, ssh started by git fails instead of prompting (for a git
/// behind a TUI that owns the tty).
pub fn batch_ssh_on_this_thread(root: &Path) {
    let configured = exec_in(root, &["config", "--get", "core.sshCommand"]).is_ok_and(|o| o.ok);
    SSH.set(default_ssh(|k| std::env::var_os(k).is_some(), configured));
}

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

fn command(dir: &Path, args: &[&str]) -> Command {
    let mut c = Command::new("git");
    // A repo's config must not make a mere status run a program.
    c.args(["-c", "core.fsmonitor=false"]);
    // Paths are file names, never globs or pathspec magic. Only where paths are given: the
    // flag reaches hooks as an environment variable.
    if args.contains(&"--") {
        c.arg("--literal-pathspecs");
    }
    c.args(args)
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_EDITOR", "true")
        .env("GIT_SEQUENCE_EDITOR", "true")
        .env("LC_ALL", "C")
        .stdin(Stdio::null());
    if let Some(ssh) = SSH.get() {
        c.env("GIT_SSH_COMMAND", ssh);
    }
    c
}

fn exec_in(dir: &Path, args: &[&str]) -> Res<Out> {
    output(command(dir, args).output())
}

fn output(o: std::io::Result<std::process::Output>) -> Res<Out> {
    let o = o.map_err(|e| format!("git: {e}"))?;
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

    /// With nothing to continue, a resolved path is left as a plain modification.
    fn unstage_if_no_op(&self, op: Option<Op>, path: &str) -> Res<()> {
        if op.is_some() {
            return Ok(());
        }
        self.run(&["reset", "-q", "--", path]).map(|_| ())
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
        let args = [
            "status",
            "--porcelain=v2",
            "--branch",
            "-z",
            "--untracked-files=all",
        ];
        // No index refresh on disk: a polling status must not contend for index.lock.
        let o = output(
            command(&self.root, &args)
                .env("GIT_OPTIONAL_LOCKS", "0")
                .output(),
        )?;
        if !o.ok {
            return Err(msg(&o));
        }
        let o = o.stdout;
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
            Kind::Untracked => {
                let file = self.root.join(p);
                // A lossily decoded name matches no file: nothing would be removed.
                if p.contains('\u{fffd}') && file.symlink_metadata().is_err() {
                    return Err(format!("{p}: name is not UTF-8, delete it by hand"));
                }
                remove_file(&file)
            }
            Kind::Added => {
                self.run(&["rm", "-f", "--cached", "--", p])?;
                remove_file(&self.root.join(p))
            }
            Kind::Renamed { from } => {
                if self.root.join(from).symlink_metadata().is_ok() {
                    return Err(format!("{from} exists: move it away first"));
                }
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

    fn stage(&self, c: &Change) -> Res<()> {
        if c.kind == Kind::Conflicted {
            return Err(format!("resolve the conflict in {} first", c.path));
        }
        let mut args = vec!["add", "-A", "--", c.path.as_str()];
        if let Kind::Renamed { from } = &c.kind
            && self.exec(&["ls-files", "--error-unmatch", "--", from])?.ok
        {
            args.push(from);
        }
        self.run(&args).map(|_| ())
    }

    fn unstage(&self, c: &Change) -> Res<()> {
        if c.kind == Kind::Conflicted {
            return Err(format!("resolve the conflict in {} first", c.path));
        }
        let mut args = Vec::new();
        if self.has_head() {
            args.extend(["reset", "-q", "HEAD", "--"]);
        } else {
            args.extend(["rm", "--cached", "-q", "-f", "--ignore-unmatch", "--"]);
        }
        args.push(&c.path);
        if let Kind::Renamed { from } = &c.kind {
            args.push(from);
        }
        self.run(&args).map(|_| ())
    }

    fn log(&self) -> Res<String> {
        if !self.has_head() {
            return Ok(String::new());
        }
        self.run(&[
            "log",
            "-n",
            "200",
            "--no-color",
            "--no-show-signature",
            "--format=%h  %ar  %an  %s",
        ])
    }

    fn head_text(&self, path: &str) -> Res<Option<String>> {
        let spec = format!("HEAD:{path}");
        let t = self.exec(&["cat-file", "-t", &spec])?;
        if !t.ok || t.stdout.trim() != "blob" {
            return Ok(None);
        }
        self.run(&["cat-file", "blob", &spec]).map(Some)
    }

    fn blame(&self, path: &str, line: usize, contents: &str) -> Res<Blame> {
        let range = format!("{line},{line}");
        let args = [
            "blame",
            "-L",
            &range,
            "--porcelain",
            "--no-textconv",
            "--contents",
            "-",
            "--",
            path,
        ];
        let mut child = command(&self.root, &args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("git: {e}"))?;
        let stdin = child.stdin.take();
        let o = std::thread::scope(|s| {
            s.spawn(move || {
                // git may exit without reading (unknown path): its stderr is the error.
                if let Some(mut w) = stdin {
                    let _ = w.write_all(contents.as_bytes());
                }
            });
            output(child.wait_with_output())
        })?;
        if !o.ok {
            return Err(msg(&o));
        }
        let field = |k: &str| {
            o.stdout
                .lines()
                .find_map(|l| l.strip_prefix(k))
                .unwrap_or_default()
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        Ok(Blame {
            author: field("author ").to_string(),
            age_secs: now.saturating_sub(field("author-time ").parse().unwrap_or(now)),
            subject: field("summary ").to_string(),
            committed: !o.stdout.chars().take_while(|c| *c != ' ').all(|c| c == '0'),
        })
    }

    fn commit_push(&self, m: &str) -> Res<Push> {
        let st = self.status()?;
        if st.changes.iter().any(|c| c.kind == Kind::Conflicted) {
            return Err("resolve the conflicts first".into());
        }
        if st.staged.is_empty() {
            self.run(&["add", "-A"])?;
        }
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
        let r = self.after(&o)?;
        if r != Sync::Clean {
            return Ok(r);
        }
        // A conflicting autostash pop still exits 0, with no operation in progress.
        let st = self.status()?;
        let (bad, rest): (Vec<_>, Vec<_>) =
            st.changes.iter().partition(|c| c.kind == Kind::Conflicted);
        if bad.is_empty() {
            return Ok(Sync::Clean);
        }
        // The pop stages what applied cleanly; a commit must not take only that.
        for c in rest.into_iter().filter(|c| st.staged.contains(&c.path)) {
            self.unstage(c)?;
        }
        Ok(Sync::Conflicts(
            bad.into_iter().map(|c| c.path.clone()).collect(),
        ))
    }

    fn resolve(&self, path: &str, side: Side) -> Res<()> {
        let op = self.detect_op()?;
        // Without an operation (autostash pop) "theirs" is the stash, so mine. Only for
        // a conflicted path: the `rm` below must not hit anything else.
        if op.is_none() && !self.conflicts().iter().any(|p| p == path) {
            return Err(format!("{path} is not conflicted"));
        }
        let flag = match (op, side) {
            (None | Some(Op::Rebase), Side::Mine) | (Some(Op::Merge), Side::Remote) => "--theirs",
            _ => "--ours",
        };
        let o = self.exec(&["checkout", flag, "--", path])?;
        if !o.ok {
            if !o.stderr.contains("does not have") {
                return Err(msg(&o));
            }
            self.run(&["rm", "-f", "--", path])?;
        } else {
            self.run(&["add", "--", path])?;
        }
        self.unstage_if_no_op(op, path)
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
        let op = self.detect_op()?;
        self.run(&["add", "-A", "--", path])?;
        self.unstage_if_no_op(op, path)
    }

    fn continue_op(&self) -> Res<Sync> {
        let op = self
            .detect_op()?
            .ok_or("no merge in progress: once resolved, commit with c")?;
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
            None => Err("nothing to abort: your changes are also in git stash".into()),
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
    fn discard_takes_paths_literally() {
        let Some(e) = setup() else { return };
        let r = &e.a.root;
        fs::write(r.join("*"), "v1\n").unwrap();
        commit_all(r, "star");
        fs::write(r.join("*"), "v2\n").unwrap();
        let stale = find(&e.a, "*");
        // The file leaves the repo behind the status' back: `*` must not glob.
        git(r, &["--literal-pathspecs", "rm", "-q", "-f", "--", "*"]);
        git(r, &["commit", "-q", "-m", "gone"]);
        fs::write(r.join("base.txt"), "x\n").unwrap();
        let _ = e.a.discard(&stale);
        assert_eq!(read(&e.a, "base.txt"), "x\n");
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

    fn staged(g: &Git) -> (Vec<String>, Vec<String>) {
        let s = g.status().unwrap();
        (s.staged, s.partial)
    }

    #[cfg(unix)]
    #[test]
    fn status_runs_no_fsmonitor_program() {
        use std::os::unix::fs::PermissionsExt;
        let Some(e) = setup() else { return };
        let r = &e.a.root;
        let marker = r.join(".git/ran");
        let hook = r.join(".git/fsmonitor.sh");
        fs::write(&hook, format!("#!/bin/sh\ntouch '{}'\n", marker.display())).unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        git(r, &["config", "core.fsmonitor", hook.to_str().unwrap()]);
        let _ = fs::remove_file(&marker);
        e.a.status().unwrap();
        assert!(!marker.exists());
    }

    #[test]
    fn status_leaves_index_alone() {
        let Some(e) = setup() else { return };
        let r = &e.a.root;
        // Same content, new mtime: a normal `git status` would rewrite the index.
        let f = fs::File::options()
            .write(true)
            .open(r.join("base.txt"))
            .unwrap();
        f.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(1000))
            .unwrap();
        let before = fs::read(r.join(".git/index")).unwrap();
        let st = e.a.status().unwrap();
        assert_eq!(fs::read(r.join(".git/index")).unwrap(), before);
        assert_eq!(st.oid.unwrap(), git(r, &["rev-parse", "HEAD"]).trim());
    }

    #[test]
    fn stage_unstage_roundtrip() {
        let Some(e) = setup() else { return };
        let r = &e.a.root;
        fs::write(r.join("base.txt"), "x\n").unwrap();
        fs::remove_file(r.join("del.txt")).unwrap();
        fs::write(r.join("u.txt"), "u\n").unwrap();
        fs::write(r.join("*.txt"), "star\n").unwrap();
        e.a.stage(&find(&e.a, "*.txt")).unwrap();
        assert_eq!(staged(&e.a).0, ["*.txt"], "path is literal");
        e.a.unstage(&find(&e.a, "*.txt")).unwrap();
        for p in ["base.txt", "del.txt", "u.txt"] {
            e.a.stage(&find(&e.a, p)).unwrap();
        }
        let (s, part) = staged(&e.a);
        assert_eq!(s, ["base.txt", "del.txt", "u.txt"]);
        assert!(part.is_empty());
        fs::write(r.join("base.txt"), "y\n").unwrap();
        assert_eq!(staged(&e.a).1, ["base.txt"]);
        for p in ["base.txt", "del.txt", "u.txt"] {
            e.a.unstage(&find(&e.a, p)).unwrap();
        }
        assert!(staged(&e.a).0.is_empty());
        assert_eq!(read(&e.a, "base.txt"), "y\n");
        assert_eq!(read(&e.a, "u.txt"), "u\n");
        assert!(!r.join("del.txt").exists());
    }

    #[test]
    fn stage_unstage_rename() {
        let Some(e) = setup() else { return };
        let r = &e.a.root;
        git(r, &["mv", "ren.txt", "ren2.txt"]);
        fs::write(r.join("ren2.txt"), "rename me\nline\nline2\nline3\nmore\n").unwrap();
        e.a.stage(&find(&e.a, "ren2.txt")).unwrap();
        assert_eq!(staged(&e.a), (vec!["ren2.txt".into()], vec![]));
        e.a.unstage(&find(&e.a, "ren2.txt")).unwrap();
        assert!(staged(&e.a).0.is_empty());
        assert!(r.join("ren2.txt").exists() && !r.join("ren.txt").exists());
        assert_eq!(find(&e.a, "ren.txt").kind, Kind::Deleted);
        assert_eq!(find(&e.a, "ren2.txt").kind, Kind::Untracked);
    }

    #[test]
    fn stage_unstage_without_head() {
        if !have_git() {
            return;
        }
        let t = tempfile::tempdir().unwrap();
        init(t.path());
        let g = Git::open(t.path()).unwrap();
        fs::write(t.path().join("f.txt"), "f\n").unwrap();
        assert_eq!(g.status().unwrap().oid, None);
        g.stage(&find(&g, "f.txt")).unwrap();
        fs::write(t.path().join("f.txt"), "g\n").unwrap();
        g.unstage(&find(&g, "f.txt")).unwrap();
        assert_eq!(find(&g, "f.txt").kind, Kind::Untracked);
        assert_eq!(read(&g, "f.txt"), "g\n");
        assert_eq!(g.log().unwrap(), "");
        assert_eq!(g.head_text("f.txt").unwrap(), None);
        assert!(g.blame("f.txt", 1, "g\n").is_err());
    }

    #[test]
    fn stage_refuses_conflicts() {
        let Some(e) = setup() else { return };
        diverge(&e);
        e.a.sync().unwrap();
        let c = find(&e.a, "base.txt");
        assert!(e.a.stage(&c).is_err());
        assert!(e.a.unstage(&c).is_err());
        assert_eq!(find(&e.a, "base.txt").kind, Kind::Conflicted);
    }

    #[test]
    fn commit_takes_only_the_staged_set() {
        let Some(e) = setup() else { return };
        let r = &e.a.root;
        fs::write(r.join("base.txt"), "x\n").unwrap();
        fs::write(r.join("u.txt"), "u\n").unwrap();
        e.a.stage(&find(&e.a, "base.txt")).unwrap();
        fs::write(r.join("base.txt"), "y\n").unwrap();
        assert_eq!(e.a.commit_push("staged").unwrap(), Push::Pushed);
        assert_eq!(git(&e.remote, &["show", "main:base.txt"]), "x\n");
        assert_eq!(read(&e.a, "base.txt"), "y\n");
        assert_eq!(find(&e.a, "base.txt").kind, Kind::Modified);
        assert_eq!(find(&e.a, "u.txt").kind, Kind::Untracked);
        // Nothing staged: everything goes in.
        assert_eq!(e.a.commit_push("rest").unwrap(), Push::Pushed);
        assert!(e.a.status().unwrap().changes.is_empty());
    }

    #[test]
    fn log_lines_and_head_text() {
        let Some(e) = setup() else { return };
        fs::write(e.a.root.join("n.txt"), "n\n").unwrap();
        commit_all(&e.a.root, "second one");
        let l = e.a.log().unwrap();
        let v: Vec<&str> = l.lines().collect();
        assert_eq!(v.len(), 2, "{l}");
        let h = git(&e.a.root, &["rev-parse", "--short", "HEAD"]);
        assert!(v[0].starts_with(h.trim()), "{l}");
        assert!(
            v[0].contains("ago") && v[0].ends_with("t  second one"),
            "{l}"
        );
        fs::write(e.a.root.join("base.txt"), "x\n").unwrap();
        assert_eq!(
            e.a.head_text("base.txt").unwrap().as_deref(),
            Some("one\ntwo\nthree\n")
        );
        fs::write(e.a.root.join("u.txt"), "u\n").unwrap();
        assert_eq!(e.a.head_text("u.txt").unwrap(), None);
    }

    #[test]
    fn blame_lines() {
        let Some(e) = setup() else { return };
        let text = "one\nNEW\nthree\n";
        let b = e.a.blame("base.txt", 1, text).unwrap();
        assert_eq!((b.author.as_str(), b.subject.as_str()), ("t", "base"));
        assert!(b.committed && b.age_secs < 3600);
        assert!(!e.a.blame("base.txt", 2, text).unwrap().committed);
        assert!(e.a.blame("base.txt", 9, text).is_err());
        assert!(e.a.blame("nope.txt", 1, "x\n").is_err());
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

    /// B commits to base.txt, A has it modified and uncommitted: the autostash pop conflicts.
    fn pop_conflict(e: &Env) {
        fs::write(e.b.root.join("base.txt"), "one\nREMOTE\nthree\n").unwrap();
        e.b.commit_push("remote").unwrap();
        fs::write(e.a.root.join("base.txt"), "one\nMINE\nthree\n").unwrap();
        fs::write(e.a.root.join("del.txt"), "also mine\n").unwrap();
        assert_eq!(
            e.a.sync().unwrap(),
            Sync::Conflicts(vec!["base.txt".into()])
        );
        assert_eq!(e.a.status().unwrap().op, None);
    }

    #[test]
    fn autostash_pop_conflict_is_reported_and_never_committed() {
        let Some(e) = setup() else { return };
        pop_conflict(&e);
        assert!(e.a.commit_push("markers").is_err());
        assert_eq!(find(&e.a, "base.txt").kind, Kind::Conflicted);
    }

    #[test]
    fn resolve_without_op_leaves_a_plain_change() {
        for (side, want) in [(Side::Mine, "MINE"), (Side::Remote, "REMOTE")] {
            let Some(e) = setup() else { return };
            pop_conflict(&e);
            e.a.resolve("base.txt", side).unwrap();
            assert_eq!(read(&e.a, "base.txt"), format!("one\n{want}\nthree\n"));
            assert!(e.a.status().unwrap().staged.is_empty());
        }
        let Some(e) = setup() else { return };
        pop_conflict(&e);
        assert!(e.a.continue_op().unwrap_err().contains("commit with c"));
        assert!(e.a.abort_op().unwrap_err().contains("git stash"));
        fs::write(e.a.root.join("base.txt"), "one\nBOTH\nthree\n").unwrap();
        e.a.mark_resolved("base.txt").unwrap();
        assert_eq!(find(&e.a, "base.txt").kind, Kind::Modified);
        assert!(e.a.status().unwrap().staged.is_empty());
    }

    #[test]
    fn discard_of_a_copy_keeps_the_source() {
        let Some(e) = setup() else { return };
        let r = &e.a.root;
        git(r, &["config", "status.renames", "copies"]);
        let old = read(&e.a, "ren.txt");
        fs::write(r.join("copy.txt"), &old).unwrap();
        fs::write(r.join("ren.txt"), format!("{old}more\n")).unwrap();
        git(r, &["add", "-A"]);
        let c = find(&e.a, "copy.txt");
        assert_eq!(c.kind, Kind::Added);
        e.a.discard(&c).unwrap();
        assert!(!r.join("copy.txt").exists());
        assert_eq!(read(&e.a, "ren.txt"), format!("{old}more\n"));
    }

    #[test]
    fn discard_of_a_rename_refuses_to_overwrite_the_old_name() {
        let Some(e) = setup() else { return };
        let r = &e.a.root;
        git(r, &["mv", "ren.txt", "ren2.txt"]);
        let c = find(&e.a, "ren2.txt");
        fs::write(r.join("ren.txt"), "new work\n").unwrap();
        assert!(e.a.discard(&c).unwrap_err().contains("ren.txt"));
        assert_eq!(read(&e.a, "ren.txt"), "new work\n");
        assert!(r.join("ren2.txt").exists());
    }

    #[cfg(unix)]
    #[test]
    fn hooks_do_not_inherit_literal_pathspecs() {
        use std::os::unix::fs::PermissionsExt;
        let Some(e) = setup() else { return };
        let r = &e.a.root;
        let hook = r.join(".git/hooks/pre-commit");
        fs::write(
            &hook,
            "#!/bin/sh\necho \"${GIT_LITERAL_PATHSPECS-unset}\" > .git/seen\n",
        )
        .unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(r.join("f.txt"), "f\n").unwrap();
        e.a.commit_push("f").unwrap();
        assert_eq!(read(&e.a, ".git/seen"), "unset\n");
    }

    #[test]
    fn batch_ssh_only_when_nothing_else_is_set() {
        let want = Some("ssh -oBatchMode=yes");
        assert_eq!(default_ssh(|_| false, false), want);
        assert_eq!(default_ssh(|_| false, true), None);
        for k in ["GIT_SSH", "GIT_SSH_COMMAND"] {
            assert_eq!(default_ssh(|v| v == k, false), None, "{k}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn discard_of_a_non_utf8_name_is_an_error() {
        use std::os::unix::ffi::OsStrExt;
        let Some(e) = setup() else { return };
        let p = e.a.root.join(std::ffi::OsStr::from_bytes(b"bad\xff.txt"));
        if fs::write(&p, "x\n").is_err() {
            return;
        }
        let c = find(&e.a, "bad\u{fffd}.txt");
        assert!(e.a.discard(&c).is_err());
        assert!(p.exists());
    }
}
