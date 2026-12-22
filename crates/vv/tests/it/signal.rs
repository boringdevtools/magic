//! The binary under a pty (util-linux `script`): signals take the normal exit path.

use std::fs;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
    let t = Instant::now();
    while !ok() {
        assert!(t.elapsed() < Duration::from_secs(10), "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// vv on `a.txt` with a job that writes vv's pid and later `marker`.
fn start(d: &Path) -> (Child, String) {
    fs::write(d.join("a.txt"), "x\n").unwrap();
    let mut c = Command::new("script")
        .args(["-qfec"])
        .arg(format!(
            "stty cols 80 rows 24; exec '{}' a.txt",
            env!("CARGO_BIN_EXE_vv")
        ))
        .arg("/dev/null")
        .current_dir(d)
        .env("HOME", d)
        .env("XDG_STATE_HOME", d.join("state"))
        .env("SHELL", "/bin/sh")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // Type once the alternate screen is up (raw mode precedes it); keep draining after.
    let mut out = c.stdout.take().unwrap();
    let (up, started) = mpsc::channel();
    std::thread::spawn(move || {
        let (mut seen, mut buf) = (Vec::new(), [0; 4096]);
        while let Ok(n @ 1..) = out.read(&mut buf) {
            if seen.len() < 1 << 16 {
                seen.extend_from_slice(&buf[..n]);
                if seen.windows(8).any(|w| w == b"\x1b[?1049h") {
                    let _ = up.send(());
                }
            }
        }
    });
    started
        .recv_timeout(Duration::from_secs(10))
        .expect("vv up");
    let stdin = c.stdin.as_mut().unwrap();
    stdin
        .write_all(b":!echo $PPID > pid; sleep 1; touch marker\r")
        .unwrap();
    stdin.flush().unwrap();
    let pid = d.join("pid");
    wait_for("pid", || {
        fs::read_to_string(&pid).is_ok_and(|s| s.ends_with('\n'))
    });
    let pid = fs::read_to_string(pid).unwrap().trim().to_string();
    (c, pid)
}

fn alive(pid: &str) -> bool {
    fs::read_to_string(format!("/proc/{pid}/stat"))
        .is_ok_and(|s| !s.rsplit(')').next().unwrap_or("").starts_with(" Z"))
}

fn gone_cleanly(d: &Path, mut c: Child, pid: &str, how: &str) {
    wait_for(how, || !alive(pid));
    std::thread::sleep(Duration::from_millis(1300));
    assert!(!d.join("marker").exists(), "{how}: job survived");
    let session = fs::read_to_string(d.join("state/magic/vv/session")).unwrap_or_default();
    assert!(session.contains("a.txt"), "{how}: no session");
    let _ = c.kill();
    let _ = c.wait();
}

#[test]
fn signals_kill_the_job_and_save_the_session() {
    for sig in ["-HUP", "-TERM", "-INT"] {
        let d = tempfile::tempdir().unwrap();
        let (c, pid) = start(d.path());
        let ok = Command::new("kill").args([sig, &pid]).status().unwrap();
        assert!(ok.success());
        gone_cleanly(d.path(), c, &pid, sig);
    }
}

#[test]
fn a_closed_terminal_ends_vv() {
    let d = tempfile::tempdir().unwrap();
    let (mut c, pid) = start(d.path());
    // Takes the master side of the pty with it.
    c.kill().unwrap();
    gone_cleanly(d.path(), c, &pid, "hangup");
}
