//! Job table, foreground wait, fg/bg, terminal hand-over, termios save/restore, tty grab (T5).
//! Method of the round-2 spike (shell-2-eval.md 3): handlers (not SIG_IGN) for the job-control signals,
//! children in own process groups, `tcsetpgrp` with SIGTTOU blocked only around the call, then SIGCONT.
use nix::errno::Errno;
use nix::sys::signal::{SigSet, SigmaskHow, Signal, killpg, pthread_sigmask};
use nix::sys::termios::{SetArg, Termios, tcgetattr, tcsetattr};
use nix::sys::wait::{WaitPidFlag, WaitStatus, waitpid};
use nix::unistd::{Pid, getpgrp, getpid, setpgid, tcgetpgrp, tcsetpgrp};
use std::io::{IsTerminal, Write};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum State {
    Running,
    Stopped,
    Done(i32),
}

pub struct Job {
    pub id: usize, // 0 while a foreground job has not stopped
    pub pgid: Pid,
    pub left: Vec<Pid>, // not exited yet
    pub last: Pid,      // its status is the job's status
    pub status: i32,
    pub text: String,
    pub state: State,
    pub bg: bool,
    /// In its own process group (job control); else in the shell's group (`$(…)`, scripts).
    own: bool,
    tmodes: Option<Termios>,
}

pub struct Jobs {
    pub list: Vec<Job>,
    /// Job control: interactive with a tty (C3: none when reading a script or `-c`).
    pub control: bool,
    pub hup: Arc<AtomicBool>,
    shell_pgid: Pid,
    shell_tmodes: Option<Termios>,
    pub warned: bool,
}

/// Status of a waited child in shell terms (128+N on signal N).
pub fn status_of(ws: WaitStatus) -> Option<(Pid, i32)> {
    match ws {
        WaitStatus::Exited(p, c) => Some((p, c)),
        WaitStatus::Signaled(p, s, _) => Some((p, 128 + s as i32)),
        _ => None,
    }
}

fn with_ttou_blocked<T>(f: impl FnOnce() -> T) -> T {
    let mut set = SigSet::empty();
    set.add(Signal::SIGTTOU);
    let mut old = SigSet::empty();
    let _ = pthread_sigmask(SigmaskHow::SIG_BLOCK, Some(&set), Some(&mut old));
    let r = f();
    let _ = pthread_sigmask(SigmaskHow::SIG_SETMASK, Some(&old), None);
    r
}

fn give_tty(pgid: Pid) {
    let _ = with_ttou_blocked(|| tcsetpgrp(std::io::stdin(), pgid));
}

impl Jobs {
    /// `control` = stdin and stderr are ttys. Grabs the tty (startup order of the plan) before any
    /// handler exists, then registers flag handlers for INT, TSTP, TTIN, TTOU, QUIT, HUP.
    pub fn new(control: bool) -> Jobs {
        let hup = Arc::new(AtomicBool::new(false));
        let control = control && std::io::stdin().is_terminal();
        let mut shell_tmodes = None;
        if control {
            let tty = std::io::stdin();
            while tcgetpgrp(&tty).is_ok_and(|fg| fg != getpgrp()) {
                let _ = killpg(getpgrp(), Signal::SIGTTIN);
            }
            let _ = setpgid(Pid::from_raw(0), Pid::from_raw(0)); // EPERM as session leader: ignored
            give_tty(getpid());
            shell_tmodes = tcgetattr(&tty).ok();
            use signal_hook::consts::*;
            for sig in [SIGINT, SIGTSTP, SIGTTIN, SIGTTOU, SIGQUIT] {
                let _ = signal_hook::flag::register(sig, Arc::new(AtomicBool::new(false)));
            }
            let _ = signal_hook::flag::register(SIGHUP, hup.clone());
        }
        Jobs {
            list: Vec::new(),
            control,
            hup,
            shell_pgid: getpgrp(),
            shell_tmodes,
            warned: false,
        }
    }

    /// Add a started pipeline; returns its index in `list`.
    pub fn add(&mut self, pgid: Pid, pids: Vec<Pid>, text: &str, bg: bool, own: bool) -> usize {
        let id = if bg { self.next_id() } else { 0 };
        self.list.push(Job {
            id,
            pgid,
            last: *pids.last().expect("a job has a process"),
            left: pids,
            status: 0,
            text: text.trim().to_string(),
            state: State::Running,
            bg,
            own,
            tmodes: None,
        });
        self.list.len() - 1
    }

    fn next_id(&self) -> usize {
        self.list.iter().map(|j| j.id).max().unwrap_or(0) + 1
    }

    fn record(&mut self, ws: WaitStatus) {
        let pid = match ws.pid() {
            Some(p) => p,
            None => return,
        };
        let Some(j) = self.list.iter_mut().find(|j| j.left.contains(&pid)) else {
            return;
        };
        match ws {
            WaitStatus::Stopped(..) => j.state = State::Stopped,
            WaitStatus::Continued(_) => j.state = State::Running,
            _ => {
                if let Some((p, st)) = status_of(ws) {
                    j.left.retain(|x| *x != p);
                    if p == j.last {
                        j.status = st;
                    }
                    if j.left.is_empty() {
                        j.state = State::Done(j.status);
                    }
                }
            }
        }
    }

    /// Run job `idx` in the foreground until it exits or stops; returns its status.
    pub fn wait_fg(&mut self, idx: usize) -> i32 {
        let pgid = self.list[idx].pgid;
        if self.control && self.list[idx].own {
            if let (Some(t), State::Stopped) = (&self.list[idx].tmodes, self.list[idx].state) {
                let _ = tcsetattr(std::io::stdin(), SetArg::TCSADRAIN, t);
            }
            give_tty(pgid);
            let _ = killpg(pgid, Signal::SIGCONT); // a child stopped by SIGTTIN before the hand-over
            self.list[idx].state = State::Running;
            while self.list[idx].state == State::Running {
                match waitpid(Pid::from_raw(-pgid.as_raw()), Some(WaitPidFlag::WUNTRACED)) {
                    Ok(ws) => self.record(ws),
                    Err(Errno::EINTR) => {}
                    Err(_) => self.list[idx].state = State::Done(self.list[idx].status),
                }
            }
            give_tty(self.shell_pgid);
            let tty = std::io::stdin();
            if self.list[idx].state == State::Stopped {
                self.list[idx].tmodes = tcgetattr(&tty).ok();
            }
            if let Some(t) = &self.shell_tmodes {
                let _ = tcsetattr(&tty, SetArg::TCSADRAIN, t);
            }
        } else {
            let flags = self.control.then_some(WaitPidFlag::WUNTRACED);
            while let Some(&p) = self.list[idx].left.first() {
                match waitpid(p, flags) {
                    // in the shell's group a Ctrl-Z also reaches the child: it continues
                    Ok(WaitStatus::Stopped(p, _)) => {
                        let _ = nix::sys::signal::kill(p, Signal::SIGCONT);
                    }
                    Ok(ws) => self.record(ws),
                    Err(Errno::EINTR) => {}
                    Err(_) => self.list[idx].left.retain(|x| *x != p),
                }
            }
            self.list[idx].state = State::Done(self.list[idx].status);
        }
        let j = &mut self.list[idx];
        match j.state {
            State::Stopped => {
                if j.id == 0 {
                    let id = self.next_id();
                    self.list[idx].id = id;
                }
                let j = &self.list[idx];
                eprintln!("\n[{}]+ stopped  {}", j.id, j.text);
                128 + Signal::SIGTSTP as i32
            }
            _ => {
                let st = j.status;
                if self.control && st == 128 + Signal::SIGINT as i32 {
                    eprintln!();
                }
                self.list.remove(idx);
                st
            }
        }
    }

    /// Reap finished background jobs; prints `[n]+ done  text` when interactive.
    pub fn reap(&mut self) {
        self.poll(WaitPidFlag::WNOHANG | WaitPidFlag::WUNTRACED);
        let control = self.control;
        self.list.retain(|j| match j.state {
            State::Done(st) => {
                if control {
                    let word = if st == 0 {
                        "done".into()
                    } else {
                        format!("exit {st}")
                    };
                    eprintln!("[{}]+ {word}  {}", j.id, j.text);
                }
                false
            }
            _ => true,
        });
    }

    /// Index of the job named by `%n`, `n` or nothing (the newest).
    pub fn find(&self, arg: Option<&str>) -> Result<usize, String> {
        match arg {
            None => (0..self.list.len())
                .rev()
                .find(|&i| self.list[i].id > 0)
                .ok_or_else(|| "no current job".into()),
            Some(a) => {
                let n: usize = a
                    .trim_start_matches('%')
                    .parse()
                    .map_err(|_| format!("{a}: no such job"))?;
                self.list
                    .iter()
                    .position(|j| j.id == n)
                    .ok_or_else(|| format!("{a}: no such job"))
            }
        }
    }

    pub fn fg(&mut self, arg: Option<&str>) -> Result<i32, String> {
        let i = self.find(arg)?;
        eprintln!("{}", self.list[i].text);
        self.list[i].bg = false;
        Ok(self.wait_fg(i))
    }

    pub fn bg(&mut self, arg: Option<&str>) -> Result<i32, String> {
        let i = self.find(arg)?;
        let j = &mut self.list[i];
        if j.state == State::Stopped {
            let _ = killpg(j.pgid, Signal::SIGCONT);
            j.state = State::Running;
        }
        j.bg = true;
        eprintln!("[{}]+ {} &", j.id, j.text);
        Ok(0)
    }

    pub fn print(&mut self, out: &mut dyn Write) {
        self.reap_quiet();
        let n = self.list.len();
        for (i, j) in self.list.iter().enumerate() {
            let mark = if i + 1 == n {
                '+'
            } else if i + 2 == n {
                '-'
            } else {
                ' '
            };
            let st = match j.state {
                State::Running => "running",
                State::Stopped => "stopped",
                State::Done(_) => "done",
            };
            let _ = writeln!(out, "[{}]{mark} {st}  {}", j.id, j.text);
        }
    }

    fn reap_quiet(&mut self) {
        self.poll(WaitPidFlag::WNOHANG | WaitPidFlag::WUNTRACED | WaitPidFlag::WCONTINUED);
    }

    /// Non-blocking wait on each job pid; never `waitpid(-1)`, which would steal the children of
    /// the git worker and the atuin recorder.
    fn poll(&mut self, flags: WaitPidFlag) {
        let pids: Vec<Pid> = self.list.iter().flat_map(|j| j.left.clone()).collect();
        for p in pids {
            match waitpid(p, Some(flags)) {
                Ok(WaitStatus::StillAlive) | Err(_) => {}
                Ok(ws) => self.record(ws),
            }
        }
    }

    /// A stopped job named `text` (the newest): SIGKILL + SIGCONT and wait; its status.
    pub fn pgids(&self) -> Vec<Pid> {
        self.list.iter().map(|j| j.pgid).collect()
    }

    /// Kill the stopped job with `text` that is not in `before` (a job this call did not create stays).
    pub fn kill_stopped(&mut self, text: &str, before: &[Pid]) -> Option<i32> {
        let i = self.list.iter().rposition(|j| {
            j.state == State::Stopped && j.text == text.trim() && !before.contains(&j.pgid)
        })?;
        let _ = killpg(self.list[i].pgid, Signal::SIGKILL);
        let _ = killpg(self.list[i].pgid, Signal::SIGCONT);
        Some(self.wait_fg(i))
    }

    /// D10: the first exit with stopped jobs warns and returns false; the second proceeds.
    pub fn may_exit(&mut self) -> bool {
        if self.warned || !self.list.iter().any(|j| j.state == State::Stopped) {
            return true;
        }
        self.warned = true;
        eprintln!("msh: there are stopped jobs");
        false
    }

    /// D10: on exit and on SIGHUP, SIGHUP then SIGCONT to every job group.
    pub fn hangup_all(&self) {
        if !self.control {
            return;
        }
        for j in &self.list {
            let _ = killpg(j.pgid, Signal::SIGHUP);
            let _ = killpg(j.pgid, Signal::SIGCONT);
        }
    }
}
