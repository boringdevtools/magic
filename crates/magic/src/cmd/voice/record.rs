//! The children of `add` (recorder, ffmpeg) and `say` (worker, ffmpeg) and the signals while
//! they run: INT, TERM and HUP are only noted, so that the caller can remove what it has written
//! so far.

use std::ffi::CString;
use std::io::{BufRead, Read};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStringExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use nix::sys::signal::{SigSet, SigmaskHow, Signal, kill, pthread_sigmask};
use nix::sys::termios::{FlushArg, tcflush};
use nix::sys::wait::{WaitPidFlag, WaitStatus, waitpid};
use nix::unistd::Pid;

use super::worker::{Shared, lock};

const INTERRUPTED: &str = "interrupted, nothing saved";

enum Event {
    /// A line (`true`) or the end (`false`) of stdin.
    Line(bool),
    Signal,
}

pub struct Session {
    tx: Sender<Event>,
    rx: Receiver<Event>,
    hit: Arc<AtomicBool>,
    /// Killed by a signal.
    running: Arc<Mutex<Option<Shared>>>,
}

fn kill_running(running: &Mutex<Option<Shared>>) {
    if let Some(child) = &*lock(running) {
        let _ = lock(child).kill();
    }
}

fn stop_signals() -> SigSet {
    let mut set = SigSet::empty();
    for s in [Signal::SIGINT, Signal::SIGTERM, Signal::SIGHUP] {
        set.add(s);
    }
    set
}

impl Session {
    /// Call while the process has one thread: the others inherit the blocked mask.
    pub fn start() -> Result<Session> {
        let set = stop_signals();
        pthread_sigmask(SigmaskHow::SIG_BLOCK, Some(&set), None).context("block signals")?;
        let (tx, rx) = channel();
        let hit = Arc::new(AtomicBool::new(false));
        let running = Arc::new(Mutex::new(None));
        let (seen, send, victim) = (hit.clone(), tx.clone(), running.clone());
        std::thread::spawn(move || {
            while set.wait().is_ok() {
                seen.store(true, Ordering::SeqCst);
                kill_running(&victim);
                let _ = send.send(Event::Signal);
            }
        });
        Ok(Session {
            tx,
            rx,
            hit,
            running,
        })
    }

    pub fn interrupted(&self) -> bool {
        self.hit.load(Ordering::SeqCst)
    }

    /// Kill `child` (instead of an earlier one) when a signal arrives, or did already.
    pub fn guard(&self, child: &Shared) {
        *lock(&self.running) = Some(child.clone());
        if self.interrupted() {
            kill_running(&self.running);
        }
    }

    /// Run to the end, killed by a signal; what it wrote to stderr.
    pub fn stderr_of(&self, command: &mut Command) -> Result<String> {
        let program = command.get_program().to_string_lossy().into_owned();
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("run {program} (is it installed?)"))?;
        let pipe = child.stderr.take();
        let child = Arc::new(Mutex::new(child));
        self.guard(&child);
        let mut text = Vec::new();
        if let Some(mut pipe) = pipe {
            pipe.read_to_end(&mut text)?;
        }
        let status = lock(&child).wait()?;
        self.check()?;
        let text = String::from_utf8_lossy(&text).into_owned();
        if !status.success() {
            bail!("{program} failed ({status}):\n{}", text.trim());
        }
        Ok(text)
    }

    /// An error once a signal arrived.
    pub fn check(&self) -> Result<()> {
        if self.interrupted() {
            bail!(INTERRUPTED);
        }
        Ok(())
    }

    /// Run to the end; an error unless it succeeded.
    pub fn run(&self, argv: &[String]) -> Result<()> {
        let pid = spawn(argv)?;
        let status = waitpid(pid, None).context("wait")?;
        self.check()?;
        if !matches!(status, WaitStatus::Exited(_, 0)) {
            bail!("{} failed", argv[0]);
        }
        Ok(())
    }

    /// Run the recorder until a line arrives on stdin, then stop it with SIGINT.
    pub fn record(&self, argv: &[String]) -> Result<()> {
        // What was typed ahead (a second Enter after `y`) must not end the take. Fails, and
        // does not matter, when stdin is no terminal.
        let _ = tcflush(std::io::stdin(), FlushArg::TCIFLUSH);
        let pid = spawn(argv)?;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let read = std::io::stdin().lock().read_line(&mut String::new());
            let _ = tx.send(Event::Line(read.is_ok_and(|n| n > 0)));
        });
        loop {
            match self.rx.recv_timeout(Duration::from_millis(50)) {
                Ok(Event::Line(entered)) => {
                    stop(pid);
                    self.check()?;
                    if !entered {
                        bail!("stdin closed before Enter, nothing saved");
                    }
                    return Ok(());
                }
                Ok(Event::Signal) | Err(RecvTimeoutError::Disconnected) => {
                    stop(pid);
                    bail!(INTERRUPTED);
                }
                Err(RecvTimeoutError::Timeout) => {
                    if exited(pid) {
                        // Ctrl+C reaches the recorder too: give the signal time to show up.
                        std::thread::sleep(Duration::from_millis(100));
                        self.check()?;
                        bail!("{} stopped by itself, nothing saved", argv[0]);
                    }
                }
            }
        }
    }
}

/// Start with no signal blocked or ignored (std children would inherit the blocked mask),
/// without stdin and stdout.
fn spawn(argv: &[String]) -> Result<Pid> {
    use nix::spawn::{PosixSpawnAttr, PosixSpawnFileActions, PosixSpawnFlags, posix_spawnp};
    let mut attr = PosixSpawnAttr::init()?;
    attr.set_sigmask(&SigSet::empty())?;
    let mut default = stop_signals();
    default.add(Signal::SIGPIPE);
    attr.set_sigdefault(&default)?;
    attr.set_flags(
        PosixSpawnFlags::POSIX_SPAWN_SETSIGMASK | PosixSpawnFlags::POSIX_SPAWN_SETSIGDEF,
    )?;
    let mut actions = PosixSpawnFileActions::init()?;
    let null = std::fs::File::options()
        .read(true)
        .write(true)
        .open("/dev/null")?;
    actions.add_dup2(null.as_raw_fd(), 0)?;
    actions.add_dup2(null.as_raw_fd(), 1)?;
    let args = argv
        .iter()
        .map(|a| CString::new(a.as_str()))
        .collect::<Result<Vec<_>, _>>()?;
    let env = std::env::vars_os()
        .map(|(k, v)| {
            let mut pair = k.into_vec();
            pair.push(b'=');
            pair.extend(v.into_vec());
            CString::new(pair)
        })
        .collect::<Result<Vec<_>, _>>()?;
    posix_spawnp(&args[0], &actions, &attr, &args, &env)
        .with_context(|| format!("run {} (is it installed?)", argv[0]))
}

/// Reaps the child when it is gone.
fn exited(pid: Pid) -> bool {
    !matches!(
        waitpid(pid, Some(WaitPidFlag::WNOHANG)),
        Ok(WaitStatus::StillAlive)
    )
}

/// SIGINT so that the recorder finishes its file; SIGKILL if it hangs.
fn stop(pid: Pid) {
    if exited(pid) {
        return;
    }
    let _ = kill(pid, Signal::SIGINT);
    for _ in 0..40 {
        std::thread::sleep(Duration::from_millis(50));
        if exited(pid) {
            return;
        }
    }
    let _ = kill(pid, Signal::SIGKILL);
    let _ = waitpid(pid, None);
}
