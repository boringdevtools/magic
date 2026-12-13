//! One plugin child process and its supervisor thread (plan section 3, R2 3.5).
//!
//! A [`Plugin`] handle sends commands to a supervisor thread that owns all state: the process,
//! open request ids ([`Inflight`]) and their [`Sink`]s. The child starts lazily on the first request
//! (or at [`Plugin::start`] for `background`), must answer `hello` with `ready` (v 1) within 3 s,
//! gets `cancel` for stale ids, is killed for a line over 1 MiB, restarts at most once a minute
//! after a crash, is stopped after `idle_secs` without requests (never while `background`), gets
//! `tick` every 30 s while `background`, and stops with the `shutdown` → SIGTERM (2 s) → SIGKILL
//! (4 s) ladder. Every request id gets exactly one terminal message, also when the child dies.
//! The supervisor sleeps in `recv` while nothing is due: no wakeups while idle.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use crate::modes::{Answer, Sink};
use crate::proto::{
    self, Badge, DecodeError, Effect, EventName, HostMsg, Inflight, Item, PluginMsg, StepKind,
    Tone, Verdict,
};

use super::registry::StartError;

/// Timeouts; tests shrink them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timing {
    pub ready: Duration,
    pub soft: Duration,
    /// At most one start per window after a crash.
    pub restart_window: Duration,
    pub tick: Duration,
    /// `shutdown` → SIGTERM after this.
    pub term: Duration,
    /// `shutdown` → SIGKILL after this.
    pub kill: Duration,
}

impl Default for Timing {
    fn default() -> Timing {
        Timing {
            ready: Duration::from_millis(proto::READY_TIMEOUT_MS),
            soft: Duration::from_millis(proto::SOFT_TIMEOUT_MS),
            restart_window: Duration::from_secs(60),
            tick: Duration::from_secs(30),
            term: Duration::from_secs(2),
            kill: Duration::from_secs(4),
        }
    }
}

/// How to start the child.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spawn {
    pub argv: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
}

/// Re-check before every start (sha256 against the lock).
pub type Verify = Box<dyn Fn() -> Result<(), StartError> + Send>;

pub struct Config {
    pub name: String,
    pub spawn: Spawn,
    /// Sent first; must be a `hello`.
    pub hello: HostMsg,
    pub background: bool,
    /// `None` = never stop an idle child.
    pub idle: Option<Duration>,
    pub verify: Option<Verify>,
    pub timing: Timing,
    /// stderr and (with `debug`) redacted traces are appended here; `None` = discarded.
    pub log: Option<PathBuf>,
    pub debug: bool,
    /// Manifest `[permissions] input`: the plugin may use `type_text`.
    pub input: bool,
}

/// Mode id for a plugin effect outside an open request (or from one of its editor views). It
/// keeps the `<plugin>.` form of an in-request mode id: the daemon treats ids without a `.` as
/// trusted built-ins (`fx::secret::secret_set_for`), so the bare plugin name must never be used.
pub fn plugin_effect_mode(plugin: &str) -> String {
    format!("{plugin}.")
}

/// `type_text` without `[permissions] input` = the error the plugin gets back.
pub fn effect_denied(effect: &Effect, input: bool) -> Option<&'static str> {
    (matches!(effect, Effect::TypeText { .. }) && !input)
        .then_some("type_text needs permission input")
}

enum Cmd {
    /// `query` / `children` / `action` / `cli` with the sink for its id.
    Request(HostMsg, Sink),
    /// Anything without an id (`editor`, `effect_result`, `event`).
    Send(HostMsg),
    Start,
    Shutdown(Option<Sender<()>>),
    Line(u64, Result<PluginMsg, DecodeError>),
    Eof(u64),
}

/// Handle to a plugin supervisor. Cheap to clone; dropping every handle stops the child.
#[derive(Clone)]
pub struct Plugin {
    name: String,
    tx: Sender<Cmd>,
}

impl Plugin {
    /// Start the supervisor thread (not the child). Answers not tied to an open request (an
    /// effect while nothing is open, `editor`, `ready` with `contribute`, `error` without id) go
    /// to `events`, tagged with the plugin name as `mode`.
    pub fn spawn(cfg: Config, events: Sender<Answer>) -> Plugin {
        let (tx, rx) = channel();
        let name = cfg.name.clone();
        if let Some(dir) = cfg.log.as_deref().and_then(std::path::Path::parent) {
            let _ = fs::create_dir_all(dir);
        }
        let me = tx.clone();
        thread::Builder::new()
            .name(format!("plugin-{name}"))
            .spawn(move || Sup::new(cfg, me, events).run(rx))
            .ok();
        Plugin { name, tx }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Send a request; its answers (and effects while it is the newest open request) go to `sink`.
    pub fn request(&self, msg: HostMsg, sink: Sink) {
        if let Err(e) = self.tx.send(Cmd::Request(msg, sink))
            && let Cmd::Request(_, sink) = e.0
        {
            sink.error(format!("plugin {} is stopped", self.name));
        }
    }

    /// `editor`, `effect_result`, `event`: delivered when the child runs, dropped otherwise.
    pub fn send(&self, msg: HostMsg) {
        let _ = self.tx.send(Cmd::Send(msg));
    }

    /// Start now (background plugins at daemon start).
    pub fn start(&self) {
        let _ = self.tx.send(Cmd::Start);
    }

    /// Run the shutdown ladder and wait until the child is gone (≤ `timing.kill` + a little).
    pub fn shutdown(&self) {
        let (tx, rx) = channel();
        if self.tx.send(Cmd::Shutdown(Some(tx))).is_ok() {
            let _ = rx.recv_timeout(Duration::from_secs(10));
        }
    }
}

struct Proc {
    child: std::process::Child,
    stdin: Option<ChildStdin>,
}

enum State {
    Down,
    /// `hello` sent; requests wait in `queue`.
    Starting {
        deadline: Instant,
        queue: Vec<(HostMsg, Sink)>,
    },
    Running,
}

struct Open {
    sink: Sink,
    seen: Instant,
    warned: bool,
    items: usize,
}

struct Sup {
    cfg: Config,
    me: Sender<Cmd>,
    events: Sender<Answer>,
    proc: Option<Proc>,
    generation: u64,
    state: State,
    inflight: Inflight,
    open: BTreeMap<u64, Open>,
    /// Newest open request ids, for effect routing.
    order: Vec<u64>,
    last_start: Option<Instant>,
    crashed: bool,
    /// Permanent: protocol mismatch, files changed, cannot spawn.
    disabled: Option<String>,
    active: Instant,
    next_tick: Option<Instant>,
    masked: BTreeSet<String>,
    secret_rids: BTreeSet<String>,
}

fn row(id: &str, text: String) -> Item {
    Item {
        badge: Some(Badge {
            text: "plugin".into(),
            tone: Tone::Bad,
        }),
        ..Item::new(id, text)
    }
}

/// A trace line with masked prompt inputs and `secret_get` results replaced by `"***"`.
pub fn redact(msg: &HostMsg, masked: &BTreeSet<String>, secret_rids: &BTreeSet<String>) -> String {
    let mut m = msg.clone();
    match &mut m {
        HostMsg::Action { inputs, .. } => {
            for (k, v) in inputs.iter_mut() {
                if masked.contains(k) {
                    *v = "***".into();
                }
            }
        }
        HostMsg::EffectResult { rid, value, .. }
            if secret_rids.contains(rid.as_str()) && value.is_some() =>
        {
            *value = Some(serde_json::Value::String("***".into()));
        }
        _ => {}
    }
    proto::encode(&m)
}

impl Sup {
    fn new(cfg: Config, me: Sender<Cmd>, events: Sender<Answer>) -> Sup {
        Sup {
            cfg,
            me,
            events,
            proc: None,
            generation: 0,
            state: State::Down,
            inflight: Inflight::default(),
            open: BTreeMap::new(),
            order: Vec::new(),
            last_start: None,
            crashed: false,
            disabled: None,
            active: Instant::now(),
            next_tick: None,
            masked: BTreeSet::new(),
            secret_rids: BTreeSet::new(),
        }
    }

    fn log(&self, line: &str) {
        if let Some(p) = &self.cfg.log
            && let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(p)
        {
            // One write per line (O_APPEND): the stderr thread writes to the same file.
            let _ = f.write_all(format!("[{}] {line}\n", self.cfg.name).as_bytes());
        }
    }

    fn event(&self, msg: PluginMsg) {
        let _ = self.events.send(Answer {
            mode: self.cfg.name.clone(),
            msg,
        });
    }

    fn run(mut self, rx: Receiver<Cmd>) {
        loop {
            let cmd = match self.deadline() {
                None => match rx.recv() {
                    Ok(c) => c,
                    Err(_) => break,
                },
                Some(at) => {
                    let wait = at.saturating_duration_since(Instant::now());
                    match rx.recv_timeout(wait) {
                        Ok(c) => c,
                        Err(RecvTimeoutError::Timeout) => {
                            self.timers();
                            continue;
                        }
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }
            };
            match cmd {
                Cmd::Request(msg, sink) => self.request(msg, sink),
                Cmd::Send(msg) => {
                    if matches!(self.state, State::Running) {
                        self.write(&msg);
                    }
                }
                Cmd::Start => {
                    if matches!(self.state, State::Down) && self.disabled.is_none() {
                        let _ = self.start();
                    }
                }
                Cmd::Shutdown(done) => {
                    self.stop(true);
                    // The ladder runs on a reaper thread; wait for it here.
                    if let Some(d) = done {
                        let _ = d.send(());
                    }
                    break;
                }
                Cmd::Line(g, line) if g == self.generation => self.line(line),
                Cmd::Eof(g) if g == self.generation => self.crash("exited"),
                Cmd::Line(..) | Cmd::Eof(_) => {}
            }
        }
        // Every handle dropped (or shutdown): no orphan child.
        self.stop(true);
    }

    fn deadline(&self) -> Option<Instant> {
        let mut d: Vec<Instant> = Vec::new();
        if let State::Starting { deadline, .. } = &self.state {
            d.push(*deadline);
        }
        for o in self.open.values() {
            if !o.warned {
                d.push(o.seen + self.cfg.timing.soft);
            }
        }
        if matches!(self.state, State::Running) {
            if let Some(t) = self.next_tick {
                d.push(t);
            }
            if let Some(idle) = self.cfg.idle
                && !self.cfg.background
                && self.open.is_empty()
            {
                d.push(self.active + idle);
            }
        }
        if self.cfg.background
            && matches!(self.state, State::Down)
            && self.crashed
            && self.disabled.is_none()
            && let Some(t) = self.last_start
        {
            d.push(t + self.cfg.timing.restart_window);
        }
        d.into_iter().min()
    }

    fn timers(&mut self) {
        let now = Instant::now();
        if let State::Starting { deadline, .. } = &self.state
            && now >= *deadline
        {
            self.crash("did not answer hello within 3 s");
            return;
        }
        let soft = self.cfg.timing.soft;
        let name = self.cfg.name.clone();
        for (id, o) in &mut self.open {
            if !o.warned && now >= o.seen + soft {
                o.warned = true;
                o.sink.send(PluginMsg::Items {
                    id: *id,
                    items: vec![row(
                        "plugin-slow",
                        format!("plugin {name} is not answering"),
                    )],
                    more: true,
                    replace: false,
                    empty_text: None,
                });
            }
        }
        if matches!(self.state, State::Running) {
            if let Some(t) = self.next_tick
                && now >= t
            {
                self.write(&HostMsg::Event {
                    name: EventName::Tick,
                });
                self.next_tick = Some(now + self.cfg.timing.tick);
            }
            if let Some(idle) = self.cfg.idle
                && !self.cfg.background
                && self.open.is_empty()
                && now >= self.active + idle
            {
                self.log("idle: stopping");
                self.stop(false);
            }
        }
        if self.cfg.background
            && matches!(self.state, State::Down)
            && self.crashed
            && self.disabled.is_none()
            && self.can_start()
        {
            let _ = self.start();
        }
    }

    fn can_start(&self) -> bool {
        !self.crashed
            || self
                .last_start
                .is_none_or(|t| t.elapsed() >= self.cfg.timing.restart_window)
    }

    /// Spawn + hello. `Err` = the reason no child runs (already turned into `disabled` when final).
    fn start(&mut self) -> Result<(), String> {
        if let Some(d) = &self.disabled {
            return Err(d.clone());
        }
        if !self.can_start() {
            let left = self
                .last_start
                .map(|t| self.cfg.timing.restart_window.saturating_sub(t.elapsed()))
                .unwrap_or_default();
            return Err(format!(
                "plugin {} crashed; next start in {} s",
                self.cfg.name,
                left.as_secs().max(1)
            ));
        }
        if let Some(v) = &self.cfg.verify
            && let Err(e) = v()
        {
            let m = e.message();
            self.disabled = Some(m.clone());
            return Err(m);
        }
        let s = &self.cfg.spawn;
        let Some((a0, rest)) = s.argv.split_first() else {
            self.disabled = Some(format!("plugin {}: empty argv", self.cfg.name));
            return Err(self.disabled.clone().unwrap_or_default());
        };
        let mut cmd = Command::new(a0);
        cmd.args(rest)
            .current_dir(&s.cwd)
            .envs(s.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(if self.cfg.log.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            });
        self.last_start = Some(Instant::now());
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                let m = format!("plugin {}: cannot start {a0}: {e}", self.cfg.name);
                self.crashed = true;
                self.log(&m);
                return Err(m);
            }
        };
        self.generation += 1;
        let generation = self.generation;
        if let Some(out) = child.stdout.take() {
            let tx = self.me.clone();
            thread::spawn(move || read_lines(out, generation, &tx));
        }
        if let (Some(err), Some(log)) = (child.stderr.take(), self.cfg.log.clone()) {
            let name = self.cfg.name.clone();
            thread::spawn(move || {
                for l in BufReader::new(err).lines().map_while(Result::ok) {
                    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&log) {
                        let _ = f.write_all(format!("[{name}] stderr: {l}\n").as_bytes());
                    }
                }
            });
        }
        let stdin = child.stdin.take();
        self.proc = Some(Proc { child, stdin });
        self.inflight = Inflight::default();
        self.state = State::Starting {
            deadline: Instant::now() + self.cfg.timing.ready,
            queue: Vec::new(),
        };
        let hello = self.cfg.hello.clone();
        self.write(&hello);
        Ok(())
    }

    fn write(&mut self, msg: &HostMsg) {
        let line = proto::encode(msg);
        if self.cfg.debug {
            let t = redact(msg, &self.masked, &self.secret_rids);
            self.log(&format!("> {t}"));
        }
        let ok = match self.proc.as_mut().and_then(|p| p.stdin.as_mut()) {
            Some(w) => writeln!(w, "{line}").and_then(|()| w.flush()).is_ok(),
            None => false,
        };
        if !ok && self.proc.is_some() {
            // Broken pipe: the reader sees EOF and reports the crash.
            self.log("write failed");
        }
    }

    fn request(&mut self, msg: HostMsg, sink: Sink) {
        self.active = Instant::now();
        if matches!(self.state, State::Down)
            && let Err(e) = self.start()
        {
            sink.items(vec![row("plugin-error", e)]);
            return;
        }
        match &mut self.state {
            State::Starting { queue, .. } => queue.push((msg, sink)),
            State::Running => self.dispatch(msg, sink),
            State::Down => sink.items(vec![row(
                "plugin-error",
                format!("plugin {} is not running", self.cfg.name),
            )]),
        }
    }

    fn dispatch(&mut self, msg: HostMsg, sink: Sink) {
        let Some(id) = msg.request_id() else {
            self.write(&msg);
            return;
        };
        if let Some(old) = self.inflight.open(&msg) {
            self.open.remove(&old);
            self.order.retain(|i| *i != old);
            self.write(&HostMsg::Cancel { id: old });
        }
        self.open.insert(
            id,
            Open {
                sink,
                seen: Instant::now(),
                warned: false,
                items: 0,
            },
        );
        self.order.push(id);
        self.write(&msg);
    }

    fn line(&mut self, line: Result<PluginMsg, DecodeError>) {
        let msg = match line {
            Ok(m) => m,
            Err(DecodeError::Oversize(n)) => {
                self.crash(&format!("sent a line of {n} bytes (limit 1 MiB)"));
                return;
            }
            Err(e) => {
                self.log(&format!("bad line: {e}"));
                return;
            }
        };
        if self.cfg.debug {
            self.log(&format!("< {}", proto::encode(&msg)));
        }
        if let PluginMsg::Ready { v, .. } = &msg {
            if let State::Starting { queue, .. } = &mut self.state {
                let queue = std::mem::take(queue);
                if *v != proto::VERSION {
                    let m = format!(
                        "plugin {} speaks protocol {v}, this host speaks {}",
                        self.cfg.name,
                        proto::VERSION
                    );
                    self.disabled = Some(m.clone());
                    for (_, sink) in queue {
                        sink.items(vec![row("plugin-error", m.clone())]);
                    }
                    self.stop(false);
                    return;
                }
                self.state = State::Running;
                self.crashed = false;
                if self.cfg.background {
                    self.next_tick = Some(Instant::now() + self.cfg.timing.tick);
                }
                self.event(msg);
                for (m, sink) in queue {
                    self.dispatch(m, sink);
                }
            }
            return;
        }
        match self.inflight.accept(&msg) {
            Verdict::Stale => return,
            Verdict::Unknown => {
                self.log(&format!("answer for unknown id {:?}", msg.id()));
                return;
            }
            Verdict::Accept => {}
        }
        let msg = match msg {
            PluginMsg::Effect { rid, effect } => {
                if let Some(why) = effect_denied(&effect, self.cfg.input) {
                    if let Some(rid) = rid {
                        self.write(&HostMsg::EffectResult {
                            rid,
                            ok: false,
                            value: None,
                            error: Some(why.into()),
                        });
                    }
                    return;
                }
                if let (Some(r), Effect::SecretGet { .. }) = (&rid, &effect) {
                    self.secret_rids.insert(r.clone());
                }
                let msg = PluginMsg::Effect { rid, effect };
                match self.order.last().and_then(|i| self.open.get(i)) {
                    Some(o) => o.sink.send(msg),
                    None => {
                        let _ = self.events.send(Answer {
                            mode: plugin_effect_mode(&self.cfg.name),
                            msg,
                        });
                    }
                }
                return;
            }
            PluginMsg::Prompt {
                id,
                title,
                action,
                item,
                steps,
            } => {
                for s in &steps {
                    if s.kind == StepKind::Masked {
                        self.masked.insert(s.name.clone());
                    }
                }
                PluginMsg::Prompt {
                    id,
                    title,
                    action,
                    item,
                    steps,
                }
            }
            m => m,
        };
        let Some(id) = msg.id() else {
            self.event(msg);
            return;
        };
        let terminal = msg.is_terminal();
        let Some(o) = self.open.get_mut(&id) else {
            return;
        };
        o.seen = Instant::now();
        // It answered: the "not answering" row is only for silent requests.
        o.warned = true;
        let msg = match msg {
            PluginMsg::Items {
                id,
                mut items,
                more,
                replace,
                empty_text,
            } => {
                if replace {
                    o.items = 0;
                }
                let room = proto::MAX_ITEMS.saturating_sub(o.items);
                items.truncate(room);
                o.items += items.len();
                PluginMsg::Items {
                    id,
                    items,
                    more,
                    replace,
                    empty_text,
                }
            }
            m => m,
        };
        o.sink.send(msg);
        if terminal {
            self.open.remove(&id);
            self.order.retain(|i| *i != id);
            self.active = Instant::now();
        }
    }

    /// The child died or misbehaved: kill it, end every open id, allow a restart per window.
    fn crash(&mut self, why: &str) {
        let m = format!("plugin {} {why}", self.cfg.name);
        self.log(&m);
        let queued = match std::mem::replace(&mut self.state, State::Down) {
            State::Starting { queue, .. } => queue,
            _ => Vec::new(),
        };
        if let Some(mut p) = self.proc.take() {
            let _ = p.child.kill();
            let _ = p.child.wait();
        }
        self.crashed = true;
        self.next_tick = None;
        for (_, sink) in queued {
            sink.items(vec![row("plugin-error", m.clone())]);
        }
        for (id, o) in std::mem::take(&mut self.open) {
            o.sink.send(PluginMsg::Error {
                id: Some(id),
                message: m.clone(),
            });
        }
        self.order.clear();
    }

    /// Orderly stop. `wait` = block until the ladder finished.
    fn stop(&mut self, wait: bool) {
        for (_, sink) in match std::mem::replace(&mut self.state, State::Down) {
            State::Starting { queue, .. } => queue,
            _ => Vec::new(),
        } {
            sink.items(vec![row(
                "plugin-error",
                format!("plugin {} stopped", self.cfg.name),
            )]);
        }
        for (id, o) in std::mem::take(&mut self.open) {
            o.sink.send(PluginMsg::Error {
                id: Some(id),
                message: format!("plugin {} stopped", self.cfg.name),
            });
        }
        self.order.clear();
        self.next_tick = None;
        // Lines and EOF of the old child are ignored from here on.
        self.generation += 1;
        let Some(mut p) = self.proc.take() else {
            return;
        };
        if let Some(mut w) = p.stdin.take() {
            let _ = writeln!(w, "{}", proto::encode(&HostMsg::Shutdown));
            let _ = w.flush();
        }
        let t = self.cfg.timing;
        let h = thread::spawn(move || ladder(&mut p.child, t));
        if wait {
            let _ = h.join();
        }
    }
}

/// Wait for exit; SIGTERM after `term`, SIGKILL after `kill`.
fn ladder(child: &mut std::process::Child, t: Timing) {
    let start = Instant::now();
    let mut termed = false;
    loop {
        if let Ok(Some(_)) = child.try_wait() {
            return;
        }
        let e = start.elapsed();
        if e >= t.kill {
            let _ = child.kill();
            let _ = child.wait();
            return;
        }
        if e >= t.term && !termed {
            termed = true;
            sigterm(child.id());
        }
        thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(unix)]
fn sigterm(pid: u32) {
    use nix::sys::signal::{Signal, kill};
    use nix::unistd::Pid;
    if let Ok(p) = i32::try_from(pid) {
        let _ = kill(Pid::from_raw(p), Signal::SIGTERM);
    }
}

#[cfg(not(unix))]
fn sigterm(_pid: u32) {}

/// Read lines up to [`proto::MAX_LINE`]; an over-long line ends the reader (the host kills).
fn read_lines(out: impl Read, generation: u64, tx: &Sender<Cmd>) {
    let mut r = BufReader::with_capacity(64 * 1024, out);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let n = (&mut r)
            .take(proto::MAX_LINE as u64 + 2)
            .read_until(b'\n', &mut buf)
            .unwrap_or_default();
        if n == 0 {
            let _ = tx.send(Cmd::Eof(generation));
            return;
        }
        if buf.last() != Some(&b'\n') && buf.len() > proto::MAX_LINE {
            let _ = tx.send(Cmd::Line(generation, Err(DecodeError::Oversize(buf.len()))));
            return;
        }
        let line = String::from_utf8_lossy(&buf);
        let line = line.trim_end_matches(['\n', '\r']);
        if line.trim().is_empty() {
            continue;
        }
        if tx
            .send(Cmd::Line(generation, proto::decode_plugin(line)))
            .is_err()
        {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::Dirs;

    fn fake() -> String {
        format!("{}/tests/bin/fakeplugin", env!("CARGO_MANIFEST_DIR"))
    }

    fn fast() -> Timing {
        Timing {
            ready: Duration::from_millis(1500),
            soft: Duration::from_millis(300),
            restart_window: Duration::from_millis(800),
            tick: Duration::from_millis(100),
            term: Duration::from_millis(200),
            kill: Duration::from_millis(400),
        }
    }

    struct T {
        p: Plugin,
        events: Receiver<Answer>,
        log: PathBuf,
        _dir: tempfile::TempDir,
    }

    fn cfg_with(env: &[(&str, &str)], f: impl FnOnce(&mut Config)) -> T {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("recv.log");
        let mut e: Vec<(String, String)> = env
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        e.push(("FAKE_LOG".into(), log.to_string_lossy().into_owned()));
        let mut cfg = Config {
            name: "fake".into(),
            spawn: Spawn {
                argv: vec!["sh".into(), fake()],
                cwd: dir.path().to_path_buf(),
                env: e,
            },
            hello: HostMsg::Hello {
                v: 1,
                host: "magic-palette/test".into(),
                locale: "en".into(),
                dirs: Dirs::default(),
                caps: vec![],
            },
            background: false,
            idle: None,
            verify: None,
            timing: fast(),
            log: Some(dir.path().join("daemon.log")),
            debug: true,
            input: false,
        };
        f(&mut cfg);
        let (tx, events) = channel();
        T {
            p: Plugin::spawn(cfg, tx),
            events,
            log,
            _dir: dir,
        }
    }

    fn q(id: u64, text: &str) -> HostMsg {
        HostMsg::Query {
            id,
            mode: "m".into(),
            text: text.into(),
            submit: false,
            main: false,
        }
    }

    fn ask(t: &T, id: u64, text: &str) -> Receiver<Answer> {
        let (s, rx) = Sink::pair(id, "fake.m");
        t.p.request(q(id, text), s);
        rx
    }

    fn next(rx: &Receiver<Answer>) -> PluginMsg {
        rx.recv_timeout(Duration::from_secs(5)).expect("answer").msg
    }

    fn title(m: &PluginMsg) -> String {
        match m {
            PluginMsg::Items { items, .. } => {
                items.first().map(|i| i.title.clone()).unwrap_or_default()
            }
            PluginMsg::Error { message, .. } => message.clone(),
            other => format!("{other:?}"),
        }
    }

    fn recv_log(t: &T) -> String {
        fs::read_to_string(&t.log).unwrap_or_default()
    }

    #[test]
    fn lazy_start_hello_ready_and_answer() {
        let t = cfg_with(&[], |_| {});
        thread::sleep(Duration::from_millis(100));
        assert_eq!(recv_log(&t), "", "nothing starts before the first query");
        let rx = ask(&t, 1, "hello world");
        let m = next(&rx);
        assert_eq!(title(&m), "hello world");
        assert!(m.is_terminal());
        // ready.contribute goes to events
        let ev = t.events.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(matches!(
            ev.msg,
            PluginMsg::Ready {
                contribute: Some(_),
                ..
            }
        ));
        assert_eq!(ev.mode, "fake");
        let log = recv_log(&t);
        assert!(log.starts_with("{\"type\":\"hello\""), "{log}");
        // warm child: first rows well under 50 ms
        let mut worst = Duration::ZERO;
        for i in 0..20 {
            let at = Instant::now();
            let rx = ask(&t, 10 + i, "warm");
            assert_eq!(title(&next(&rx)), "warm");
            worst = worst.max(at.elapsed());
        }
        eprintln!("warm first rows: worst {worst:?}");
        assert!(worst < Duration::from_millis(50), "{worst:?}");
        t.p.shutdown();
    }

    #[test]
    fn stale_ids_cancelled_and_late_answers_dropped() {
        let t = cfg_with(&[], |_| {});
        let slow = ask(&t, 1, "slow");
        let fresh = ask(&t, 2, "fresh");
        assert_eq!(title(&next(&fresh)), "fresh");
        assert!(recv_log(&t).contains("{\"type\":\"cancel\",\"id\":1}"));
        assert!(slow.recv_timeout(Duration::from_millis(100)).is_err());
        // duplicate terminal for one id: the second is dropped
        let tw = ask(&t, 3, "twice");
        assert_eq!(title(&next(&tw)), "first");
        assert!(tw.recv_timeout(Duration::from_millis(150)).is_err());
        t.p.shutdown();
    }

    #[test]
    fn soft_timeout_row() {
        let t = cfg_with(&[], |_| {});
        let rx = ask(&t, 1, "slow");
        let m = next(&rx);
        assert_eq!(title(&m), "plugin fake is not answering");
        assert!(!m.is_terminal());
        t.p.shutdown();
        // stopping ends the id with one terminal message
        assert!(next(&rx).is_terminal());
    }

    #[test]
    fn answered_request_gets_no_slow_row() {
        // A login waits minutes after its first row: that plugin is answering.
        let t = cfg_with(&[], |_| {});
        let rx = ask(&t, 1, "partial");
        assert_eq!(title(&next(&rx)), "wait");
        assert!(rx.recv_timeout(Duration::from_millis(600)).is_err());
        t.p.shutdown();
    }

    #[test]
    fn item_cap() {
        let t = cfg_with(&[], |_| {});
        match next(&ask(&t, 1, "many")) {
            PluginMsg::Items { items, .. } => assert_eq!(items.len(), proto::MAX_ITEMS),
            o => panic!("{o:?}"),
        }
        t.p.shutdown();
    }

    #[test]
    fn crash_ends_ids_and_restarts_once_per_window() {
        let t = cfg_with(&[], |_| {});
        let rx = ask(&t, 1, "crash");
        let m = next(&rx);
        assert!(m.is_terminal());
        assert_eq!(title(&m), "plugin fake exited");
        // immediately: no restart inside the window
        let m = next(&ask(&t, 2, "again"));
        assert!(
            title(&m).starts_with("plugin fake crashed; next start in"),
            "{m:?}"
        );
        thread::sleep(fast().restart_window);
        assert_eq!(title(&next(&ask(&t, 3, "back"))), "back");
        t.p.shutdown();
    }

    #[test]
    fn oversize_line_kills() {
        let t = cfg_with(&[], |_| {});
        let m = next(&ask(&t, 1, "big"));
        assert!(title(&m).contains("limit 1 MiB"), "{m:?}");
        assert!(m.is_terminal());
        t.p.shutdown();
    }

    #[test]
    fn ready_timeout_and_protocol_mismatch() {
        let t = cfg_with(&[("FAKE_READY", "never")], |_| {});
        let m = next(&ask(&t, 1, "x"));
        assert_eq!(title(&m), "plugin fake did not answer hello within 3 s");
        t.p.shutdown();

        let t = cfg_with(&[("FAKE_READY", "v2")], |_| {});
        let m = next(&ask(&t, 1, "x"));
        assert_eq!(
            title(&m),
            "plugin fake speaks protocol 2, this host speaks 1"
        );
        // disabled for good: no new start
        let m = next(&ask(&t, 2, "x"));
        assert_eq!(
            title(&m),
            "plugin fake speaks protocol 2, this host speaks 1"
        );
        assert_eq!(recv_log(&t).matches("hello").count(), 1);
        t.p.shutdown();
    }

    #[test]
    fn verify_mismatch_not_started() {
        let t = cfg_with(&[], |c| {
            c.verify = Some(Box::new(|| {
                Err(StartError::Changed {
                    name: "fake".into(),
                })
            }))
        });
        let m = next(&ask(&t, 1, "x"));
        assert_eq!(
            title(&m),
            "plugin fake: files changed, run `magic palette plugin update`"
        );
        thread::sleep(Duration::from_millis(50));
        assert_eq!(recv_log(&t), "", "never spawned");
        t.p.shutdown();
    }

    #[test]
    fn plugin_without_input_permission_gets_error() {
        let t = Effect::TypeText {
            text: "x".into(),
            how: Default::default(),
        };
        assert_eq!(
            effect_denied(&t, false),
            Some("type_text needs permission input")
        );
        assert_eq!(effect_denied(&t, true), None);
        assert_eq!(effect_denied(&Effect::Hide, false), None);
    }

    #[test]
    fn effect_routing_and_result() {
        let t = cfg_with(&[], |_| {});
        let rx = ask(&t, 1, "effect");
        match next(&rx) {
            PluginMsg::Effect { rid, effect } => {
                assert_eq!(rid.as_deref(), Some("r1"));
                assert_eq!(effect, Effect::SecretGet { name: "tok".into() });
            }
            o => panic!("{o:?}"),
        }
        t.p.send(HostMsg::EffectResult {
            rid: "r1".into(),
            ok: true,
            value: Some(serde_json::json!("hunter2")),
            error: None,
        });
        assert_eq!(title(&next(&rx)), "got");
        // the plugin got the secret, the trace did not
        assert!(recv_log(&t).contains("hunter2"));
        let daemon = fs::read_to_string(t._dir.path().join("daemon.log")).unwrap();
        assert!(!daemon.contains("hunter2"), "{daemon}");
        assert!(daemon.contains("\"value\":\"***\""), "{daemon}");
        assert!(
            daemon.contains("[fake] stderr: fakeplugin stderr line"),
            "{daemon}"
        );
        t.p.shutdown();
    }

    #[test]
    fn redact_masked_inputs() {
        let masked: BTreeSet<String> = ["token".to_string()].into();
        let msg = HostMsg::Action {
            id: 1,
            action: "login".into(),
            item: None,
            inputs: [
                ("token".to_string(), "s3cret".to_string()),
                ("repo".to_string(), "o/n".to_string()),
            ]
            .into(),
        };
        let s = redact(&msg, &masked, &BTreeSet::new());
        assert!(s.contains("\"token\":\"***\"") && s.contains("o/n"), "{s}");
    }

    #[test]
    fn idle_kill_then_lazy_restart() {
        let t = cfg_with(&[], |c| c.idle = Some(Duration::from_millis(200)));
        assert_eq!(title(&next(&ask(&t, 1, "a"))), "a");
        thread::sleep(Duration::from_millis(500));
        assert!(recv_log(&t).contains("\"type\":\"shutdown\""));
        assert_eq!(title(&next(&ask(&t, 2, "b"))), "b");
        assert_eq!(recv_log(&t).matches("\"type\":\"hello\"").count(), 2);
        t.p.shutdown();
    }

    #[test]
    fn background_start_and_tick() {
        let t = cfg_with(&[], |c| {
            c.background = true;
            c.idle = Some(Duration::from_millis(50));
        });
        t.p.start();
        thread::sleep(Duration::from_millis(450));
        let log = recv_log(&t);
        assert!(log.contains("\"type\":\"hello\""));
        assert!(log.matches("\"name\":\"tick\"").count() >= 2, "{log}");
        assert!(!log.contains("shutdown"), "background ignores idle");
        // an effect inside a request goes to its sink
        let rx = ask(&t, 1, "bg");
        assert!(matches!(next(&rx), PluginMsg::Effect { .. }));
        assert_eq!(title(&next(&rx)), "bg");
        // an effect without an open request goes to events
        let _: Vec<Answer> = t.events.try_iter().collect();
        t.p.send(HostMsg::Event {
            name: EventName::Show,
        });
        let ev = t.events.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(ev.mode, "fake.");
        assert!(matches!(ev.msg, PluginMsg::Effect { .. }), "{ev:?}");
        t.p.shutdown();
    }

    #[test]
    fn unrequested_secret_set_is_attributed_to_the_plugin() {
        use crate::fx::secret::{MemStore, SecretStore, secret_set_for};
        let t = cfg_with(&[("FAKE_SHOW", "secret_set")], |_| {});
        t.p.start();
        let ready = t.events.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(matches!(ready.msg, PluginMsg::Ready { .. }), "{ready:?}");
        t.p.send(HostMsg::Event {
            name: EventName::Show,
        });
        let ev = loop {
            let ev = t.events.recv_timeout(Duration::from_secs(2)).unwrap();
            if matches!(ev.msg, PluginMsg::Effect { .. }) {
                break ev;
            }
        };
        let PluginMsg::Effect { effect, .. } = &ev.msg else {
            unreachable!()
        };
        let Effect::SecretSet { name, value, .. } = effect else {
            panic!("{effect:?}")
        };
        // The daemon runs it under `ev.mode`: a bare name would pass as a built-in.
        let m = MemStore::default();
        let e = secret_set_for(&m, &ev.mode, name, value.as_deref(), &[]).unwrap_err();
        assert_eq!(e, "secret_set needs permission secrets");
        assert_eq!(m.get("magic-palette/fake", "tok").unwrap(), None);
        t.p.shutdown();
    }

    #[test]
    fn unrequested_type_text_without_input_is_denied() {
        let t = cfg_with(&[("FAKE_SHOW", "type_text")], |_| {});
        t.p.start();
        let ready = t.events.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(matches!(ready.msg, PluginMsg::Ready { .. }), "{ready:?}");
        t.p.send(HostMsg::Event {
            name: EventName::Show,
        });
        let deadline = Instant::now() + Duration::from_secs(2);
        while !recv_log(&t).contains("type_text needs permission input") {
            assert!(Instant::now() < deadline, "{}", recv_log(&t));
            thread::sleep(Duration::from_millis(20));
        }
        assert!(
            t.events
                .try_iter()
                .all(|a| !matches!(a.msg, PluginMsg::Effect { .. }))
        );
        t.p.shutdown();
    }

    #[test]
    fn shutdown_ladder_kills_stubborn_child() {
        let t = cfg_with(&[("FAKE_TERM", "ignore")], |_| {});
        assert_eq!(title(&next(&ask(&t, 1, "a"))), "a");
        let at = Instant::now();
        t.p.shutdown();
        let e = at.elapsed();
        assert!(
            e >= fast().kill && e < fast().kill + Duration::from_secs(3),
            "{e:?}"
        );
    }
}
