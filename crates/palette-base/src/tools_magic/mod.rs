//! Modes that front the `magic` binary (eee repos, ee env files, pp power profiles, web search). The crate must not depend on
//! `magic`; these run it as a child process and read its output. Shared here: finding the binary
//! and a run helper with a timeout that keeps stdout/stderr in memory only.

pub mod env;
pub mod power;
pub mod repos;
pub mod search;
pub mod transcribe;

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Default time a `magic` child may run.
pub const TIMEOUT: Duration = Duration::from_secs(5);

/// What a finished child left behind (never written to disk).
pub struct Out {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

fn is_exec(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        p.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        p.is_file()
    }
}

/// `MAGIC_PALETTE_MAGIC_BIN`, else `magic` beside the current exe, else `magic` on `PATH`.
pub fn find_magic() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("MAGIC_PALETTE_MAGIC_BIN").filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(p));
    }
    let name = if cfg!(windows) { "magic.exe" } else { "magic" };
    if let Some(p) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|d| d.join(name)))
        .filter(|p| is_exec(p))
    {
        return Some(p);
    }
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|d| d.join(name))
            .find(|p| is_exec(p))
    })
}

/// True when `name` is an executable on `PATH`.
pub fn on_path(name: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|d| is_exec(&d.join(name))))
}

/// Run `bin args` with extra environment, stdin closed, output captured; killed after `timeout`.
pub fn run(
    bin: &Path,
    args: &[&str],
    envs: &[(&str, &str)],
    timeout: Duration,
) -> Result<Out, String> {
    let mut child = Command::new(bin)
        .args(args)
        .envs(envs.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run {}: {e}", bin.display()))?;
    fn slurp(mut r: impl Read + Send + 'static) -> std::thread::JoinHandle<String> {
        std::thread::spawn(move || {
            let mut b = Vec::new();
            let _ = r.read_to_end(&mut b);
            String::from_utf8_lossy(&b).into_owned()
        })
    }
    let so = child.stdout.take().map(slurp);
    let se = child.stderr.take().map(slurp);
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if start.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("magic timed out after {}s", timeout.as_secs()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(e) => return Err(format!("magic: {e}")),
        }
    };
    let join = |h: Option<std::thread::JoinHandle<String>>| {
        h.and_then(|h| h.join().ok()).unwrap_or_default()
    };
    Ok(Out {
        code: status.code().unwrap_or(-1),
        stdout: join(so),
        stderr: join(se),
    })
}

/// Write an executable `#!/bin/sh` script (test helper).
#[cfg(test)]
pub fn fake_bin(dir: &Path, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let p = dir.join("magic");
    std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn run_captures_and_times_out() {
        let d = tempfile::tempdir().unwrap();
        let b = fake_bin(d.path(), "echo out; echo err >&2; echo \"$X\"; exit 3");
        let o = run(&b, &[], &[("X", "v")], TIMEOUT).unwrap();
        assert_eq!(
            (o.code, o.stdout.as_str(), o.stderr.as_str()),
            (3, "out\nv\n", "err\n")
        );
        let s = fake_bin(d.path(), "sleep 5");
        let e = run(&s, &[], &[], Duration::from_millis(100)).err().unwrap();
        assert!(e.contains("timed out"), "{e}");
        assert!(run(&d.path().join("none"), &[], &[], TIMEOUT).is_err());
    }
}
