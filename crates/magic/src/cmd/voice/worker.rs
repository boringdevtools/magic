//! The client of the Python worker (`worker.py`): JSON lines on its stdin and stdout, logs on
//! its stderr. One process per `say`.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde::Serialize;
use serde_json::Value;

use super::store::Paths;

/// Stderr lines kept for the message of a crash.
const TAIL: usize = 20;
const LINE: usize = 500;

/// The first line: what to load.
#[derive(Debug, Serialize)]
pub struct Start<'a> {
    /// The local snapshot directory of the model.
    pub model: &'a Path,
    pub sample: &'a Path,
    /// Written by the worker, reused while the sample is the same.
    pub embedding: &'a Path,
    pub threads: u32,
    pub guidance: f64,
}

/// One chunk to render.
#[derive(Debug, Serialize)]
pub struct Request<'a> {
    pub n: usize,
    pub text: &'a str,
    /// `en_us` or `de`.
    pub lang: &'a str,
    pub seed: u32,
    pub speed: f64,
    /// Where the WAV goes; ends in `.part`.
    pub out: &'a Path,
}

#[derive(Debug, PartialEq)]
pub enum Reply {
    /// Length of the written WAV.
    Seconds(f64),
    /// This chunk failed; the worker goes on.
    Failed(String),
}

/// The installed Python worker, or `replacement` (`MAGIC_VOICE_WORKER`, for tests). Both only
/// see the local model.
pub fn command(paths: &Paths, replacement: Option<OsString>) -> Command {
    let mut c = match replacement {
        Some(script) => Command::new(script),
        None => {
            let venv = paths.data.join("venv");
            let mut c = Command::new(venv.join("bin/python"));
            c.arg("-I").arg(venv.join("worker.py"));
            c
        }
    };
    let hf = paths.data.join("hf");
    c.env("HF_HUB_CACHE", hf.join("hub"))
        .env("HF_MODULES_CACHE", hf.join("modules"))
        .env("HF_HOME", hf)
        .env("HF_HUB_OFFLINE", "1")
        .env("HF_HUB_DISABLE_TELEMETRY", "1");
    c
}

/// Shared with the signal thread. `Child::kill` does nothing once the child is reaped, so no
/// other process can be hit.
pub type Shared = Arc<Mutex<Child>>;

pub fn lock<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A loaded worker; killed when dropped.
pub struct Worker {
    child: Shared,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    tail: Arc<Mutex<VecDeque<String>>>,
    /// Disconnects when stderr is at its end.
    drained: Receiver<()>,
}

impl Worker {
    /// Start `command` and wait until the model is loaded. `started` gets the process before
    /// that, so that it can be killed while it loads.
    pub fn spawn(
        mut command: Command,
        start: &Start,
        started: impl FnOnce(&Shared),
    ) -> Result<Worker> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| {
                let program = command.get_program().to_string_lossy();
                format!("start the voice worker {program}")
            })?;
        let (Some(stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            bail!("the voice worker has no pipes");
        };
        let tail = Arc::new(Mutex::new(VecDeque::new()));
        let (done, drained) = channel::<()>();
        let keep = tail.clone();
        std::thread::spawn(move || {
            drain(stderr, &keep);
            drop(done);
        });
        let child = Arc::new(Mutex::new(child));
        started(&child);
        let mut worker = Worker {
            child,
            stdin,
            stdout: BufReader::new(stdout),
            tail,
            drained,
        };
        let reply = worker.exchange(start)?;
        if reply["ready"] != true {
            bail!("unexpected answer from the voice worker: {reply}");
        }
        Ok(worker)
    }

    /// Render one chunk. `Err` means the worker is gone or broken.
    pub fn render(&mut self, request: &Request) -> Result<Reply> {
        let reply = self.exchange(request)?;
        if reply["n"].as_u64() == Some(request.n as u64) {
            if let Some(e) = reply["error"].as_str() {
                return Ok(Reply::Failed(e.into()));
            }
            if let Some(s) = reply["seconds"].as_f64() {
                return Ok(Reply::Seconds(s));
            }
        }
        bail!("unexpected answer from the voice worker: {reply}")
    }

    /// Send one line, read one line.
    fn exchange(&mut self, message: &impl Serialize) -> Result<Value> {
        // Fails for a path that is not UTF-8.
        let mut line = serde_json::to_string(message)?;
        line.push('\n');
        if self.stdin.write_all(line.as_bytes()).is_err() {
            return Err(self.stopped());
        }
        let mut answer = String::new();
        match self.stdout.read_line(&mut answer) {
            Ok(n) if n > 0 => serde_json::from_str(&answer).with_context(|| {
                format!("unexpected answer from the voice worker: {}", answer.trim())
            }),
            _ => Err(self.stopped()),
        }
    }

    /// The error for a worker that closed its pipes, with what it said last.
    fn stopped(&mut self) -> anyhow::Error {
        let mut child = lock(&self.child);
        // Its own end first: a kill would hide why it stopped.
        for _ in 0..20 {
            if !matches!(child.try_wait(), Ok(None)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let mut hint = "";
        let status = match child.try_wait() {
            Ok(Some(s)) => {
                if s.signal() == Some(9) {
                    hint = "\nProbably not enough memory: it needs up to 7 GB.";
                }
                s.to_string()
            }
            _ => {
                let _ = child.kill();
                child
                    .wait()
                    .map_or_else(|e| e.to_string(), |s| s.to_string())
            }
        };
        drop(child);
        // A process it started may keep stderr open: do not wait for that one.
        let _ = self.drained.recv_timeout(Duration::from_secs(1));
        let tail = self.tail.lock().unwrap_or_else(PoisonError::into_inner);
        let lines: Vec<&str> = tail.iter().map(String::as_str).collect();
        anyhow!(
            "the voice worker stopped ({status}):\n{}{hint}",
            lines.join("\n")
        )
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let mut child = lock(&self.child);
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn drain(stderr: ChildStderr, tail: &Mutex<VecDeque<String>>) {
    for line in BufReader::new(stderr).split(b'\n') {
        let Ok(line) = line else { break };
        let line = String::from_utf8_lossy(&line);
        // Progress bars redraw one line with `\r`: keep what was shown last.
        let Some(shown) = line.split('\r').rfind(|s| !s.trim().is_empty()) else {
            continue;
        };
        let mut tail = tail.lock().unwrap_or_else(PoisonError::into_inner);
        if tail.len() == TAIL {
            tail.pop_front();
        }
        tail.push_back(shown.chars().take(LINE).collect());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn start() -> Start<'static> {
        Start {
            model: Path::new("/m"),
            sample: Path::new("/s/sample.wav"),
            embedding: Path::new("/s/embedding.json"),
            threads: 4,
            guidance: 3.0,
        }
    }

    fn request(n: usize) -> Request<'static> {
        Request {
            n,
            text: "Grüße \"you\"",
            lang: "de",
            seed: 1,
            speed: 1.0,
            out: Path::new("/c/k.wav.part"),
        }
    }

    fn sh(dir: &Path, body: &str) -> Command {
        let script = dir.join("worker.sh");
        fs::write(&script, body).unwrap();
        let mut c = Command::new("sh");
        c.arg(script).current_dir(dir);
        c
    }

    #[test]
    fn error_line_fails_the_chunk_only() {
        let tmp = tempfile::tempdir().unwrap();
        let body = "read -r a; echo \"$a\" > log; echo '{\"ready\":true}'\n\
                    read -r b; echo \"$b\" >> log; echo '{\"n\":1,\"error\":\"boom\"}'\n\
                    read -r c; echo '{\"n\":2,\"seconds\":1.5}'";
        let mut w = Worker::spawn(sh(tmp.path(), body), &start(), |_| ()).unwrap();
        assert_eq!(w.render(&request(1)).unwrap(), Reply::Failed("boom".into()));
        assert_eq!(w.render(&request(2)).unwrap(), Reply::Seconds(1.5));
        let log = fs::read_to_string(tmp.path().join("log")).unwrap();
        let lines: Vec<serde_json::Value> = log
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(
            lines[0],
            serde_json::json!({"model": "/m", "sample": "/s/sample.wav",
                "embedding": "/s/embedding.json", "threads": 4, "guidance": 3.0})
        );
        assert_eq!(
            lines[1],
            serde_json::json!({"n": 1, "text": "Grüße \"you\"", "lang": "de", "seed": 1,
                "speed": 1.0, "out": "/c/k.wav.part"})
        );
    }

    #[test]
    fn crash_shows_last_stderr_lines() {
        let tmp = tempfile::tempdir().unwrap();
        let body = "read -r a; echo '{\"ready\":true}'; read -r b\n\
                    i=0; while [ $i -lt 50 ]; do i=$((i+1)); echo \"line$i.\" >&2; done; exit 7";
        let mut w = Worker::spawn(sh(tmp.path(), body), &start(), |_| ()).unwrap();
        let e = format!("{:#}", w.render(&request(1)).unwrap_err());
        assert!(e.contains("exit status: 7") && e.contains("line50."), "{e}");
        assert!(e.contains("line31.") && !e.contains("line30."), "{e}");

        // Already while loading.
        let e = Worker::spawn(
            sh(tmp.path(), "echo 'no torch' >&2; exit 1"),
            &start(),
            |_| (),
        )
        .err()
        .unwrap();
        assert!(format!("{e:#}").contains("no torch"), "{e:#}");
    }

    #[test]
    fn drop_kills_the_worker() {
        let tmp = tempfile::tempdir().unwrap();
        let body = "read -r a; echo $$ > pid; echo '{\"ready\":true}'; exec sleep 30";
        let w = Worker::spawn(sh(tmp.path(), body), &start(), |_| ()).unwrap();
        let pid = fs::read_to_string(tmp.path().join("pid")).unwrap();
        drop(w);
        // Gone and reaped.
        let alive = Command::new("kill")
            .args(["-0", pid.trim()])
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(!alive.success());
    }

    #[test]
    fn replacement_script_or_the_installed_python() {
        let paths = Paths {
            config: "/c/voice.toml".into(),
            data: "/d".into(),
            cache: "/k".into(),
        };
        let c = command(&paths, None);
        assert_eq!(c.get_program(), "/d/venv/bin/python");
        assert_eq!(
            c.get_args().collect::<Vec<_>>(),
            ["-I", "/d/venv/worker.py"]
        );
        let envs: Vec<_> = c.get_envs().collect();
        for (k, v) in [
            ("HF_HOME", "/d/hf"),
            ("HF_HUB_OFFLINE", "1"),
            ("HF_HUB_DISABLE_TELEMETRY", "1"),
        ] {
            assert!(envs.contains(&(k.as_ref(), Some(v.as_ref()))), "{k}");
        }
        let c = command(&paths, Some("/t/fake".into()));
        assert_eq!(c.get_program(), "/t/fake");
        assert_eq!(c.get_args().count(), 0);
    }
}
