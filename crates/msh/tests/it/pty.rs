//! Pty harness: msh (or any program) runs on a pty slave as session leader (`setsid -c`), a reader
//! thread collects the master output. No unsafe, no extra crates.
#![allow(dead_code)]
use crate::vt::Screen;
use nix::pty::{Winsize, openpty};
use std::fs::File;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub struct Pty {
    child: Child,
    master: File,
    out: Arc<Mutex<Vec<u8>>>,
    tty: PathBuf,
    rows: u16,
    cols: u16,
}

fn setsid_ok() -> bool {
    Command::new("setsid")
        .arg("--help")
        .output()
        .is_ok_and(|o| {
            String::from_utf8_lossy(&o.stdout).contains("--ctty")
                || String::from_utf8_lossy(&o.stdout).contains("-c,")
        })
}

impl Pty {
    /// Run the msh binary. `None` (with a note on stderr) when `setsid -c` is unavailable.
    pub fn spawn(args: &[&str], env: &[(&str, &str)], rows: u16, cols: u16) -> Option<Pty> {
        Pty::spawn_cmd(env!("CARGO_BIN_EXE_msh"), args, env, rows, cols)
    }

    pub fn spawn_cmd(
        prog: &str,
        args: &[&str],
        env: &[(&str, &str)],
        rows: u16,
        cols: u16,
    ) -> Option<Pty> {
        if !setsid_ok() {
            eprintln!("skip: setsid without -c");
            return None;
        }
        let ws = Winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let pty = openpty(Some(&ws), None).expect("openpty");
        let tty = nix::unistd::ttyname(&pty.slave).expect("ttyname");
        let mut cmd = Command::new("setsid");
        cmd.arg("-c").arg(prog).args(args);
        for (k, v) in env {
            cmd.env(k, v);
        }
        cmd.stdin(Stdio::from(pty.slave.try_clone().unwrap()))
            .stdout(Stdio::from(pty.slave.try_clone().unwrap()))
            .stderr(Stdio::from(pty.slave));
        let child = cmd.spawn().expect("spawn setsid");
        let master = File::from(pty.master);
        let out = Arc::new(Mutex::new(Vec::new()));
        let (mut reader, sink) = (master.try_clone().unwrap(), out.clone());
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                sink.lock().unwrap().extend_from_slice(&buf[..n]);
            }
        });
        Some(Pty {
            child,
            master,
            out,
            tty,
            rows,
            cols,
        })
    }

    pub fn send(&mut self, bytes: &[u8]) {
        self.master.write_all(bytes).expect("write to pty");
    }

    /// Everything the child wrote so far.
    pub fn output(&self) -> String {
        String::from_utf8_lossy(&self.out.lock().unwrap()).into_owned()
    }

    /// Wait until `needle` appears in the output; returns the time it took.
    pub fn expect(&self, needle: &str, timeout: Duration) -> Result<Duration, String> {
        let start = Instant::now();
        loop {
            if self.output().contains(needle) {
                return Ok(start.elapsed());
            }
            if start.elapsed() > timeout {
                return Err(format!(
                    "timeout waiting for {needle:?}; got {:?}",
                    self.output()
                ));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Resize the pty (the kernel sends SIGWINCH to the foreground group).
    pub fn resize(&mut self, rows: u16, cols: u16) {
        let st = Command::new("stty")
            .arg("-F")
            .arg(&self.tty)
            .args(["rows", &rows.to_string(), "cols", &cols.to_string()])
            .status()
            .expect("stty");
        assert!(st.success());
        (self.rows, self.cols) = (rows, cols);
    }

    pub fn screen(&self) -> Screen {
        let mut s = Screen::new(self.rows as usize, self.cols as usize);
        s.feed(&self.out.lock().unwrap());
        s
    }

    pub fn wait(&mut self) -> ExitStatus {
        self.child.wait().expect("wait")
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn cat_echoes_a_line() {
    let Some(mut p) = Pty::spawn_cmd("/bin/cat", &[], &[], 24, 80) else {
        return;
    };
    p.send(b"hi\r");
    p.expect("hi", Duration::from_secs(5)).unwrap();
    p.send(b"\x04"); // Ctrl-D ends cat
    assert!(p.wait().success());
}

#[test]
fn resize_is_seen_by_stty() {
    let Some(mut p) = Pty::spawn_cmd("/bin/sh", &["-c", "read x; stty size"], &[], 24, 80) else {
        return;
    };
    p.resize(10, 40);
    p.send(b"\r");
    p.expect("10 40", Duration::from_secs(5)).unwrap();
    assert!(p.wait().success());
}

/// `MSH_CONFIG` for pty tests: the plain `msh❯ ` prompt, no OSC 7/title.
pub fn plain_config() -> &'static str {
    static P: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    P.get_or_init(|| {
        let p = std::env::temp_dir().join(format!("msh-plain-{}.toml", std::process::id()));
        let cfg = "[prompt]\nparts = []\nsymbol = \"msh❯ \"\n[term]\ntitle = false\nosc7 = false\n";
        std::fs::write(&p, cfg).unwrap();
        p.to_string_lossy().into_owned()
    })
}
