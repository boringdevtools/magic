//! Hardened `git` runner for teach marketplaces (teach-2-eval.md 2.6).
//! Pure argv/env builders, a timeout runner and clone/refresh/pin/diff helpers.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

/// Default per-command timeout.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);

/// One process to run: program, argv, extra env, working directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spec {
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub cwd: Option<PathBuf>,
}

/// Captured result of a finished process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

fn s(v: &str) -> String {
    v.to_string()
}

fn hardened_env(allow_file: bool) -> Vec<(String, String)> {
    let protos = if allow_file {
        "https:ssh:file"
    } else {
        "https:ssh"
    };
    vec![
        (s("GIT_TERMINAL_PROMPT"), s("0")),
        (s("GIT_ALLOW_PROTOCOL"), s(protos)),
    ]
}

fn base_args(allow_file: bool) -> Vec<String> {
    [
        "-c",
        "protocol.ext.allow=never",
        "-c",
        if allow_file {
            "protocol.file.allow=user"
        } else {
            "protocol.file.allow=never"
        },
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "submodule.recurse=false",
    ]
    .iter()
    .map(|a| s(a))
    .collect()
}

/// Refuse values git could read as options.
fn check_arg(v: &str) -> Result<(), String> {
    if v.is_empty() || v.starts_with('-') {
        Err(format!("refusing option-like git argument `{v}`"))
    } else {
        Ok(())
    }
}

fn git(extra: &[&str], cwd: Option<&Path>, allow_file: bool) -> Spec {
    let mut args = base_args(allow_file);
    args.extend(extra.iter().map(|a| s(a)));
    Spec {
        program: s("git"),
        args,
        env: hardened_env(allow_file),
        cwd: cwd.map(Path::to_path_buf),
    }
}

/// `git clone --depth 1 --no-tags --single-branch [--branch <ref>] -- <url> <dest>`.
pub fn clone_spec(url: &str, dest: &Path, git_ref: Option<&str>, allow_file: bool) -> Spec {
    let dest = dest.to_string_lossy();
    let mut extra = vec!["clone", "--depth", "1", "--no-tags", "--single-branch"];
    if let Some(r) = git_ref {
        extra.push("--branch");
        extra.push(r);
    }
    extra.extend(["--no-recurse-submodules", "--", url, &dest]);
    git(&extra, None, allow_file)
}

/// `git fetch --depth 1 --no-tags origin <ref|sha>` in `dir`.
pub fn fetch_spec(dir: &Path, target: &str, allow_file: bool) -> Spec {
    git(
        &[
            "fetch",
            "--depth",
            "1",
            "--no-tags",
            "--no-recurse-submodules",
            "origin",
            target,
        ],
        Some(dir),
        allow_file,
    )
}

/// Full-history fetch of `target` (fallback when a shallow sha fetch is refused).
pub fn fetch_full_spec(dir: &Path, target: &str, allow_file: bool) -> Spec {
    git(
        &[
            "fetch",
            "--depth",
            "2147483647",
            "--no-tags",
            "--no-recurse-submodules",
            "origin",
            target,
            "+refs/heads/*:refs/remotes/origin/*",
        ],
        Some(dir),
        allow_file,
    )
}

/// Detached forced checkout of `rev` (a sha or `FETCH_HEAD`).
pub fn checkout_spec(dir: &Path, rev: &str, allow_file: bool) -> Spec {
    git(
        &["checkout", "--detach", "--force", "--quiet", rev, "--"],
        Some(dir),
        allow_file,
    )
}

/// `git rev-parse HEAD` in `dir`.
pub fn rev_parse_spec(dir: &Path, allow_file: bool) -> Spec {
    git(&["rev-parse", "HEAD"], Some(dir), allow_file)
}

/// `git diff --no-index` between two files (exit 1 = differences).
pub fn diff_spec(a: &Path, b: &Path) -> Spec {
    let (a, b) = (a.to_string_lossy(), b.to_string_lossy());
    git(
        &[
            "diff",
            "--no-index",
            "--no-color",
            "--no-ext-diff",
            "--",
            &a,
            &b,
        ],
        None,
        false,
    )
}

/// True for exactly 40 lowercase or uppercase hex digits.
pub fn is_sha40(v: &str) -> bool {
    v.len() == 40 && v.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Captured bytes per stream; the rest is read and discarded.
const CAPTURE_CAP: usize = 4 * 1024 * 1024;
/// How long to wait for the pipes to close after the child exited.
const DRAIN_GRACE: Duration = Duration::from_secs(2);

struct Drain {
    buf: Arc<Mutex<Vec<u8>>>,
    done: mpsc::Receiver<()>,
}

impl Drain {
    /// Wait until `deadline` for EOF, then return what was read so far.
    fn finish(self, deadline: Instant) -> String {
        let left = deadline.saturating_duration_since(Instant::now());
        let _ = self.done.recv_timeout(left);
        let buf = self.buf.lock().map(|b| b.clone()).unwrap_or_default();
        String::from_utf8_lossy(&buf).into_owned()
    }
}

fn drain(pipe: Option<Box<dyn Read + Send>>) -> Drain {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let (tx, done) = mpsc::channel();
    let shared = Arc::clone(&buf);
    std::thread::spawn(move || {
        if let Some(mut p) = pipe {
            let mut chunk = [0u8; 8192];
            while let Ok(n) = p.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                if let Ok(mut b) = shared.lock() {
                    let room = CAPTURE_CAP.saturating_sub(b.len());
                    b.extend_from_slice(&chunk[..n.min(room)]);
                }
            }
        }
        let _ = tx.send(());
    });
    Drain { buf, done }
}

/// Run a spec; kill it and fail when it outlives `timeout`.
pub fn run(spec: &Spec, timeout: Duration) -> Result<Output, String> {
    let mut cmd = Command::new(&spec.program);
    cmd.args(&spec.args)
        .envs(spec.env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(d) = &spec.cwd {
        cmd.current_dir(d);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("cannot run {}: {e}", spec.program))?;
    let out_t = drain(child.stdout.take().map(|p| Box::new(p) as _));
    let err_t = drain(child.stderr.take().map(|p| Box::new(p) as _));
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "{} timed out after {}s",
                    spec.program,
                    timeout.as_secs_f32()
                ));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(e) => return Err(format!("waiting for {}: {e}", spec.program)),
        }
    };
    let deadline = Instant::now() + DRAIN_GRACE;
    Ok(Output {
        code: status.code(),
        stdout: out_t.finish(deadline),
        stderr: err_t.finish(deadline),
    })
}

/// Run and require exit 0; error carries git's stderr.
fn run_ok(spec: &Spec, timeout: Duration) -> Result<Output, String> {
    let out = run(spec, timeout)?;
    if out.code == Some(0) {
        Ok(out)
    } else {
        Err(format!(
            "git {} failed ({}): {}",
            spec.args
                .iter()
                .find(|a| !a.starts_with('-') && !a.contains('='))
                .map_or("", |a| a),
            out.code.map_or(s("signal"), |c| c.to_string()),
            out.stderr.trim()
        ))
    }
}

/// HEAD sha of the checkout in `dir`.
pub fn head_sha(dir: &Path, timeout: Duration, allow_file: bool) -> Result<String, String> {
    Ok(run_ok(&rev_parse_spec(dir, allow_file), timeout)?
        .stdout
        .trim()
        .to_string())
}

/// Clone `url` into `dir`, or refresh an existing clone, to `git_ref` (default HEAD). Returns HEAD sha.
/// An existing clone whose `origin` differs from `url` is deleted and cloned again.
pub fn sync(
    dir: &Path,
    url: &str,
    git_ref: Option<&str>,
    timeout: Duration,
    allow_file: bool,
) -> Result<String, String> {
    check_arg(url)?;
    if let Some(r) = git_ref {
        check_arg(r)?;
    }
    if dir.join(".git").exists() {
        let origin = run(&origin_spec(dir, allow_file), timeout)
            .ok()
            .filter(|o| o.code == Some(0))
            .map(|o| o.stdout.trim().to_string());
        if origin.as_deref() == Some(url) {
            run_ok(
                &fetch_spec(dir, git_ref.unwrap_or("HEAD"), allow_file),
                timeout,
            )?;
            run_ok(&checkout_spec(dir, "FETCH_HEAD", allow_file), timeout)?;
            return head_sha(dir, timeout, allow_file);
        }
        std::fs::remove_dir_all(dir)
            .map_err(|e| format!("cannot replace {}: {e}", dir.display()))?;
    }
    run_ok(&clone_spec(url, dir, git_ref, allow_file), timeout)?;
    head_sha(dir, timeout, allow_file)
}

fn origin_spec(dir: &Path, allow_file: bool) -> Spec {
    git(&["remote", "get-url", "origin"], Some(dir), allow_file)
}

/// Check out the 40-hex `sha` in an existing clone: shallow fetch, else full fetch. Returns HEAD sha.
pub fn pin(dir: &Path, sha: &str, timeout: Duration, allow_file: bool) -> Result<String, String> {
    pin_with(dir, sha, timeout, true, allow_file)
}

fn pin_with(
    dir: &Path,
    sha: &str,
    timeout: Duration,
    shallow_first: bool,
    allow_file: bool,
) -> Result<String, String> {
    if !is_sha40(sha) {
        return Err(format!("not a 40-hex commit sha: {sha}"));
    }
    check_arg(sha)?;
    let shallow = shallow_first && run_ok(&fetch_spec(dir, sha, allow_file), timeout).is_ok();
    if !shallow {
        run_ok(&fetch_full_spec(dir, sha, allow_file), timeout)?;
    }
    run_ok(&checkout_spec(dir, sha, allow_file), timeout)?;
    let head = head_sha(dir, timeout, allow_file)?;
    if head.eq_ignore_ascii_case(sha) {
        Ok(head)
    } else {
        Err(format!("checkout of {sha} resolved to {head}"))
    }
}

/// Unified diff of two files; empty string when identical.
pub fn diff_files(a: &Path, b: &Path, timeout: Duration) -> Result<String, String> {
    let out = run(&diff_spec(a, b), timeout)?;
    match out.code {
        Some(0 | 1) => Ok(out.stdout),
        _ => Err(format!("git diff failed: {}", out.stderr.trim())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const T: Duration = Duration::from_secs(30);

    fn have_git() -> bool {
        Command::new("git")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    }

    macro_rules! need_git {
        () => {
            if !have_git() {
                eprintln!("note: git not found, skipping");
                return;
            }
        };
    }

    fn v(a: &[&str]) -> Vec<String> {
        a.iter().map(|x| x.to_string()).collect()
    }

    fn pre() -> Vec<String> {
        v(&[
            "-c",
            "protocol.ext.allow=never",
            "-c",
            "protocol.file.allow=never",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "submodule.recurse=false",
        ])
    }

    fn with(extra: &[&str]) -> Vec<String> {
        let mut a = pre();
        a.extend(v(extra));
        a
    }

    fn env() -> Vec<(String, String)> {
        vec![
            ("GIT_TERMINAL_PROMPT".into(), "0".into()),
            ("GIT_ALLOW_PROTOCOL".into(), "https:ssh".into()),
        ]
    }

    #[test]
    fn clone_argv_and_env() {
        let sp = clone_spec("https://h/r.git", Path::new("/c/d"), None, false);
        assert_eq!(sp.program, "git");
        assert_eq!(
            sp.args,
            with(&[
                "clone",
                "--depth",
                "1",
                "--no-tags",
                "--single-branch",
                "--no-recurse-submodules",
                "--",
                "https://h/r.git",
                "/c/d"
            ])
        );
        assert_eq!(sp.env, env());
        assert_eq!(sp.cwd, None);
        let sp = clone_spec("u", Path::new("/c/d"), Some("v1"), false);
        assert_eq!(
            sp.args,
            with(&[
                "clone",
                "--depth",
                "1",
                "--no-tags",
                "--single-branch",
                "--branch",
                "v1",
                "--no-recurse-submodules",
                "--",
                "u",
                "/c/d"
            ])
        );
    }

    #[test]
    fn fetch_checkout_revparse_diff_argv() {
        let d = Path::new("/c/d");
        let sp = fetch_spec(d, "main", false);
        assert_eq!(
            sp.args,
            with(&[
                "fetch",
                "--depth",
                "1",
                "--no-tags",
                "--no-recurse-submodules",
                "origin",
                "main"
            ])
        );
        assert_eq!((sp.env.clone(), sp.cwd.clone()), (env(), Some(d.into())));
        let sp = fetch_full_spec(d, "abc", false);
        assert_eq!(
            sp.args,
            with(&[
                "fetch",
                "--depth",
                "2147483647",
                "--no-tags",
                "--no-recurse-submodules",
                "origin",
                "abc",
                "+refs/heads/*:refs/remotes/origin/*"
            ])
        );
        let sp = checkout_spec(d, "FETCH_HEAD", false);
        assert_eq!(
            sp.args,
            with(&[
                "checkout",
                "--detach",
                "--force",
                "--quiet",
                "FETCH_HEAD",
                "--"
            ])
        );
        assert_eq!(sp.env, env());
        let sp = rev_parse_spec(d, false);
        assert_eq!(sp.args, with(&["rev-parse", "HEAD"]));
        assert_eq!(sp.cwd, Some(d.into()));
        let sp = diff_spec(Path::new("a"), Path::new("b"));
        assert_eq!(
            sp.args,
            with(&[
                "diff",
                "--no-index",
                "--no-color",
                "--no-ext-diff",
                "--",
                "a",
                "b"
            ])
        );
        assert_eq!(sp.env, env());
    }

    #[test]
    fn allow_file_widens_protocols() {
        let sp = clone_spec("u", Path::new("/d"), None, true);
        assert!(sp.args.contains(&"protocol.file.allow=user".to_string()));
        assert!(
            sp.env
                .contains(&("GIT_ALLOW_PROTOCOL".into(), "https:ssh:file".into()))
        );
    }

    #[test]
    fn option_like_refs_refused() {
        let d = Path::new("/nonexistent");
        let e = sync(d, "https://h/r.git", Some("--upload-pack=x"), T, false).unwrap_err();
        assert!(e.contains("option-like"), "{e}");
        let e = sync(d, "-oProxy", None, T, false).unwrap_err();
        assert!(e.contains("option-like"), "{e}");
        assert!(pin(d, "-x", T, false).is_err());
    }

    #[test]
    fn sync_reclones_on_origin_change() {
        need_git!();
        let (t, url1, work) = fixture();
        commit(&work, "one");
        let (t2, url2, work2) = fixture();
        commit(&work2, "other");
        let dir = t.path().join("cache");
        sync(&dir, &url1, None, T, true).unwrap();
        assert_eq!(fs::read_to_string(dir.join("f.txt")).unwrap(), "one");
        sync(&dir, &url2, None, T, true).unwrap();
        assert_eq!(fs::read_to_string(dir.join("f.txt")).unwrap(), "other");
        drop(t2);
    }

    #[test]
    fn run_caps_output_and_does_not_wait_for_grandchild() {
        let sh = |c: &str| Spec {
            program: "sh".into(),
            args: v(&["-c", c]),
            env: vec![],
            cwd: None,
        };
        let t0 = Instant::now();
        let o = run(&sh("sleep 20 & echo hi"), T).unwrap();
        assert_eq!(o.stdout.trim(), "hi");
        assert!(t0.elapsed() < Duration::from_secs(8), "{:?}", t0.elapsed());
        let o = run(&sh("head -c 6000000 /dev/zero"), T).unwrap();
        assert_eq!(o.stdout.len(), CAPTURE_CAP);
    }

    #[test]
    fn sha40_check() {
        assert_eq!(DEFAULT_TIMEOUT, Duration::from_secs(60));
        assert!(is_sha40(&"a".repeat(40)));
        assert!(!is_sha40(&"a".repeat(39)));
        assert!(!is_sha40(&"g".repeat(40)));
        assert!(pin(Path::new("/nonexistent"), "main", T, false).is_err());
    }

    fn g(dir: &Path, args: &[&str]) -> String {
        let o = Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    }

    fn commit(work: &Path, content: &str) -> String {
        fs::write(work.join("f.txt"), content).unwrap();
        g(work, &["add", "."]);
        g(work, &["commit", "-q", "-m", content]);
        g(work, &["push", "-q", "origin", "HEAD:refs/heads/main"]);
        g(work, &["rev-parse", "HEAD"])
    }

    /// (tempdir, file:// url, work tree)
    fn fixture() -> (tempfile::TempDir, String, PathBuf) {
        let t = tempfile::tempdir().unwrap();
        let bare = t.path().join("r.git");
        let work = t.path().join("w");
        fs::create_dir_all(&work).unwrap();
        let o = Command::new("git")
            .args(["init", "-q", "--bare", "-b", "main"])
            .arg(&bare)
            .output()
            .unwrap();
        assert!(o.status.success());
        g(&work, &["init", "-q", "-b", "main"]);
        g(&work, &["remote", "add", "origin", bare.to_str().unwrap()]);
        let url = format!("file://{}", bare.display());
        (t, url, work)
    }

    #[test]
    fn clone_then_refresh() {
        need_git!();
        let (t, url, work) = fixture();
        let c1 = commit(&work, "one");
        let dir = t.path().join("cache");
        assert_eq!(sync(&dir, &url, None, T, true).unwrap(), c1);
        assert_eq!(fs::read_to_string(dir.join("f.txt")).unwrap(), "one");
        let c2 = commit(&work, "two");
        assert_eq!(sync(&dir, &url, None, T, true).unwrap(), c2);
        assert_eq!(fs::read_to_string(dir.join("f.txt")).unwrap(), "two");
        assert_eq!(sync(&dir, &url, Some("main"), T, true).unwrap(), c2);
        assert!(
            sync(
                &t.path().join("x"),
                "file:///nonexistent/r.git",
                None,
                T,
                true
            )
            .is_err()
        );
    }

    #[test]
    fn pin_first_sha_shallow_and_fallback() {
        need_git!();
        let (t, url, work) = fixture();
        let c1 = commit(&work, "one");
        let c2 = commit(&work, "two");
        for shallow_first in [true, false] {
            let dir = t.path().join(format!("c{shallow_first}"));
            assert_eq!(sync(&dir, &url, None, T, true).unwrap(), c2);
            assert_eq!(pin_with(&dir, &c1, T, shallow_first, true).unwrap(), c1);
            assert_eq!(fs::read_to_string(dir.join("f.txt")).unwrap(), "one");
        }
        let dir = t.path().join("c-pub");
        sync(&dir, &url, None, T, true).unwrap();
        assert_eq!(pin(&dir, &c1, T, true).unwrap(), c1);
        assert!(pin(&dir, &"0".repeat(40), T, true).is_err());
    }

    #[test]
    fn diff_two_files() {
        need_git!();
        let t = tempfile::tempdir().unwrap();
        let (a, b) = (t.path().join("a"), t.path().join("b"));
        fs::write(&a, "x\n").unwrap();
        fs::write(&b, "y\n").unwrap();
        let d = diff_files(&a, &b, T).unwrap();
        assert!(d.contains("-x") && d.contains("+y"), "{d}");
        assert_eq!(diff_files(&a, &a, T).unwrap(), "");
    }

    #[test]
    fn timeout_kills_sleep() {
        let sp = Spec {
            program: "sleep".into(),
            args: v(&["30"]),
            env: vec![],
            cwd: None,
        };
        let t0 = Instant::now();
        let e = run(&sp, Duration::from_millis(200)).unwrap_err();
        assert!(e.contains("timed out"), "{e}");
        assert!(t0.elapsed() < Duration::from_secs(10));
        let ok = run(
            &Spec {
                args: v(&["0"]),
                ..sp
            },
            T,
        )
        .unwrap();
        assert_eq!(ok.code, Some(0));
    }
}
