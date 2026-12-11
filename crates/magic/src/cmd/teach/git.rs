//! Hardened `git` runner for teach marketplaces (teach-2-eval.md 2.6).
//! Pure argv/env builders, a timeout runner and clone/refresh/pin/diff helpers.
#![cfg_attr(not(test), allow(dead_code))]

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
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

fn hardened_env() -> Vec<(String, String)> {
    vec![(s("GIT_TERMINAL_PROMPT"), s("0"))]
}

fn base_args() -> Vec<String> {
    [
        "-c",
        "protocol.ext.allow=never",
        "-c",
        "protocol.file.allow=user",
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "submodule.recurse=false",
    ]
    .iter()
    .map(|a| s(a))
    .collect()
}

fn git(extra: &[&str], cwd: Option<&Path>) -> Spec {
    let mut args = base_args();
    args.extend(extra.iter().map(|a| s(a)));
    Spec {
        program: s("git"),
        args,
        env: hardened_env(),
        cwd: cwd.map(Path::to_path_buf),
    }
}

/// `git clone --depth 1 --no-tags --single-branch [--branch <ref>] -- <url> <dest>`.
pub fn clone_spec(url: &str, dest: &Path, git_ref: Option<&str>) -> Spec {
    let dest = dest.to_string_lossy();
    let mut extra = vec!["clone", "--depth", "1", "--no-tags", "--single-branch"];
    if let Some(r) = git_ref {
        extra.push("--branch");
        extra.push(r);
    }
    extra.extend(["--no-recurse-submodules", "--", url, &dest]);
    git(&extra, None)
}

/// `git fetch --depth 1 --no-tags origin <ref|sha>` in `dir`.
pub fn fetch_spec(dir: &Path, target: &str) -> Spec {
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
    )
}

/// Full-history fetch of `target` (fallback when a shallow sha fetch is refused).
pub fn fetch_full_spec(dir: &Path, target: &str) -> Spec {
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
    )
}

/// Detached forced checkout of `rev` (a sha or `FETCH_HEAD`).
pub fn checkout_spec(dir: &Path, rev: &str) -> Spec {
    git(
        &["checkout", "--detach", "--force", "--quiet", rev, "--"],
        Some(dir),
    )
}

/// `git rev-parse HEAD` in `dir`.
pub fn rev_parse_spec(dir: &Path) -> Spec {
    git(&["rev-parse", "HEAD"], Some(dir))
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
    )
}

/// True for exactly 40 lowercase or uppercase hex digits.
pub fn is_sha40(v: &str) -> bool {
    v.len() == 40 && v.bytes().all(|b| b.is_ascii_hexdigit())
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
    let drain = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut p) = pipe {
                let _ = p.read_to_end(&mut buf);
            }
            String::from_utf8_lossy(&buf).into_owned()
        })
    };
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
    Ok(Output {
        code: status.code(),
        stdout: out_t.join().unwrap_or_default(),
        stderr: err_t.join().unwrap_or_default(),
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
pub fn head_sha(dir: &Path, timeout: Duration) -> Result<String, String> {
    Ok(run_ok(&rev_parse_spec(dir), timeout)?
        .stdout
        .trim()
        .to_string())
}

/// Clone `url` into `dir`, or refresh an existing clone, to `git_ref` (default HEAD). Returns HEAD sha.
pub fn sync(
    dir: &Path,
    url: &str,
    git_ref: Option<&str>,
    timeout: Duration,
) -> Result<String, String> {
    if dir.join(".git").exists() {
        run_ok(&fetch_spec(dir, git_ref.unwrap_or("HEAD")), timeout)?;
        run_ok(&checkout_spec(dir, "FETCH_HEAD"), timeout)?;
    } else {
        run_ok(&clone_spec(url, dir, git_ref), timeout)?;
    }
    head_sha(dir, timeout)
}

/// Check out the 40-hex `sha` in an existing clone: shallow fetch, else full fetch. Returns HEAD sha.
pub fn pin(dir: &Path, sha: &str, timeout: Duration) -> Result<String, String> {
    pin_with(dir, sha, timeout, true)
}

fn pin_with(
    dir: &Path,
    sha: &str,
    timeout: Duration,
    shallow_first: bool,
) -> Result<String, String> {
    if !is_sha40(sha) {
        return Err(format!("not a 40-hex commit sha: {sha}"));
    }
    let shallow = shallow_first && run_ok(&fetch_spec(dir, sha), timeout).is_ok();
    if !shallow {
        run_ok(&fetch_full_spec(dir, sha), timeout)?;
    }
    run_ok(&checkout_spec(dir, sha), timeout)?;
    let head = head_sha(dir, timeout)?;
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
            "protocol.file.allow=user",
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
        vec![("GIT_TERMINAL_PROMPT".into(), "0".into())]
    }

    #[test]
    fn clone_argv_and_env() {
        let sp = clone_spec("https://h/r.git", Path::new("/c/d"), None);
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
        let sp = clone_spec("u", Path::new("/c/d"), Some("v1"));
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
        let sp = fetch_spec(d, "main");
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
        let sp = fetch_full_spec(d, "abc");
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
        let sp = checkout_spec(d, "FETCH_HEAD");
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
        let sp = rev_parse_spec(d);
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
    fn sha40_check() {
        assert_eq!(DEFAULT_TIMEOUT, Duration::from_secs(60));
        assert!(is_sha40(&"a".repeat(40)));
        assert!(!is_sha40(&"a".repeat(39)));
        assert!(!is_sha40(&"g".repeat(40)));
        assert!(pin(Path::new("/nonexistent"), "main", T).is_err());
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
        assert_eq!(sync(&dir, &url, None, T).unwrap(), c1);
        assert_eq!(fs::read_to_string(dir.join("f.txt")).unwrap(), "one");
        let c2 = commit(&work, "two");
        assert_eq!(sync(&dir, &url, None, T).unwrap(), c2);
        assert_eq!(fs::read_to_string(dir.join("f.txt")).unwrap(), "two");
        assert_eq!(sync(&dir, &url, Some("main"), T).unwrap(), c2);
        assert!(sync(&t.path().join("x"), "file:///nonexistent/r.git", None, T).is_err());
    }

    #[test]
    fn pin_first_sha_shallow_and_fallback() {
        need_git!();
        let (t, url, work) = fixture();
        let c1 = commit(&work, "one");
        let c2 = commit(&work, "two");
        for shallow_first in [true, false] {
            let dir = t.path().join(format!("c{shallow_first}"));
            assert_eq!(sync(&dir, &url, None, T).unwrap(), c2);
            assert_eq!(pin_with(&dir, &c1, T, shallow_first).unwrap(), c1);
            assert_eq!(fs::read_to_string(dir.join("f.txt")).unwrap(), "one");
        }
        let dir = t.path().join("c-pub");
        sync(&dir, &url, None, T).unwrap();
        assert_eq!(pin(&dir, &c1, T).unwrap(), c1);
        assert!(pin(&dir, &"0".repeat(40), T).is_err());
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
