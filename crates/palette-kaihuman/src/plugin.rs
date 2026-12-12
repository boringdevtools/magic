//! Stdio loop and dispatch table (protocol v1, `palette_core::proto`).
//!
//! - The reader thread decodes host lines. `query` / `children` / `action` / `cli` each run on
//!   their own thread with a [`Req`] that sends the answers; every request ends with exactly one
//!   terminal message (an `Err` from a handler becomes `error`, a handler that sent nothing
//!   terminal gets `done`). `cancel` marks the request: later sends are dropped.
//! - `editor`, `event` and `shutdown` go, in order, to one serial thread (the braindump state
//!   machine and background refreshes must not race).
//! - `effect_result` wakes [`Cx::effect_wait`].
//!
//! Item ids are `"<mode>:<rest>"` ([`item_id`]): `children` and `action` are routed by that
//! prefix, the mode gets `<rest>`. An `action` without a mode prefix (global `[[action]]`s,
//! `default` on a non-mode item) goes to the `actions` mode with the full item id; an action
//! named `cli-…` (the answer to a prompt a `cli` request sent) goes to `cli::action`.

use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use palette_core::proto::{
    self, Contribute, DetailFormat, Dirs, EditorEvent, Effect, EventName, HostMsg, Item, PluginMsg,
    PromptStep, Stream,
};

use crate::auth::token::{self, SecretStore};
use crate::config::{self, Env, Settings};
use crate::gh::client::Client;
use crate::modes;

/// Mode ids, as in `plugins/kaihuman/plugin.toml` (`[[mode]] id`), plus `actions` (global
/// actions; never queried).
pub const MODE_IDS: &[&str] = &[
    "bookmarks",
    "prompts",
    "commands",
    "files",
    "ideas",
    "capture",
    "business",
    "repos",
    "github",
    "github-work",
    "braindumps",
    "usage",
    "actions",
];

/// The dispatch table: one entry per id in [`MODE_IDS`].
pub fn modes_table() -> Vec<(&'static str, Box<dyn KMode>)> {
    vec![
        ("bookmarks", modes::bookmarks::new()),
        ("prompts", modes::prompts::new()),
        ("commands", modes::commands::new()),
        ("files", modes::files::new()),
        ("ideas", modes::ideas::new()),
        ("capture", modes::capture::new()),
        ("business", modes::business::new()),
        ("repos", modes::repos::new()),
        ("github", modes::github::new()),
        ("github-work", modes::work::new()),
        ("braindumps", modes::braindumps::new()),
        ("usage", modes::usage::new()),
        ("actions", modes::actions::new()),
    ]
}

/// `"<mode>:<rest>"`.
pub fn item_id(mode: &str, rest: &str) -> String {
    format!("{mode}:{rest}")
}

/// Splits an item id into a known mode id and the rest.
pub fn split_item<'a>(id: &'a str, known: &[&str]) -> Option<(&'a str, &'a str)> {
    let (m, rest) = id.split_once(':')?;
    known.contains(&m).then_some((m, rest))
}

/// A `query`.
#[derive(Clone, Debug, PartialEq)]
pub struct Query {
    pub mode: String,
    pub text: String,
    pub submit: bool,
    pub main: bool,
}

/// An `action` (or a finished prompt). `item` is the rest after `"<mode>:"` (the full id for
/// the `actions` mode).
#[derive(Clone, Debug, PartialEq)]
pub struct Act {
    pub action: String,
    pub item: Option<String>,
    pub inputs: BTreeMap<String, String>,
}

/// An `editor` event from the host.
#[derive(Clone, Debug, PartialEq)]
pub struct EditorMsg {
    pub view: String,
    pub event: EditorEvent,
    pub text: Option<String>,
    pub key: Option<String>,
    pub item: Option<String>,
    /// Built-in editor buffer revision of `text` (cap `editor_builtin`); `None` otherwise.
    pub rev: Option<u64>,
}

/// A `cli` request.
#[derive(Clone, Debug, PartialEq)]
pub struct CliReq {
    pub argv: Vec<String>,
    pub tty: bool,
    pub cwd: String,
}

/// One kaihuman mode. Handlers run on request threads; `editor` / `event` / `shutdown` on the
/// serial thread. Answer through `req`; return `Err` to send one `error`.
pub trait KMode: Send + Sync {
    fn query(&self, cx: &Cx, req: &Req, q: &Query) -> Result<(), String>;
    fn children(&self, _cx: &Cx, _req: &Req, _item: &str) -> Result<(), String> {
        Err("nothing below this item".into())
    }
    fn action(&self, _cx: &Cx, _req: &Req, act: &Act) -> Result<(), String> {
        Err(format!("unknown action {}", act.action))
    }
    fn editor(&self, _cx: &Cx, _ev: &EditorMsg) {}
    fn event(&self, _cx: &Cx, _name: EventName) {}
    fn shutdown(&self, _cx: &Cx) {}
}

/// A mode that is not implemented yet (M0 stubs).
pub struct Stub(pub &'static str);

impl KMode for Stub {
    fn query(&self, _cx: &Cx, _req: &Req, _q: &Query) -> Result<(), String> {
        Err(format!("kaihuman: mode {} is not implemented yet", self.0))
    }
}

/// Writes one JSON line per message (shared by every thread).
#[derive(Clone)]
pub struct Out(Arc<Mutex<Box<dyn Write + Send>>>);

impl Out {
    pub fn new(w: impl Write + Send + 'static) -> Self {
        Out(Arc::new(Mutex::new(Box::new(w))))
    }

    pub fn send(&self, msg: &PluginMsg) {
        let line = proto::encode(msg);
        if let Ok(mut w) = self.0.lock() {
            let _ = w.write_all(line.as_bytes());
            let _ = w.write_all(b"\n");
            let _ = w.flush();
        }
    }
}

/// What `hello` told the plugin.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hello {
    pub host: String,
    pub locale: String,
    pub dirs: Option<Dirs>,
    pub caps: Vec<String>,
}

type Waiters = Mutex<HashMap<String, mpsc::Sender<Result<Option<serde_json::Value>, String>>>>;

/// Shared context: environment, keyring, clock, output, effects. Cheap to clone.
#[derive(Clone)]
pub struct Cx {
    pub env: Arc<Env>,
    pub secrets: Arc<dyn SecretStore>,
    clock: Arc<dyn Fn() -> u64 + Send + Sync>,
    out: Out,
    waiters: Arc<Waiters>,
    rid: Arc<AtomicU64>,
    hello: Arc<RwLock<Hello>>,
    serial: Arc<Mutex<Option<mpsc::Sender<Serial>>>>,
    /// Built-in editor buffer revision of the last editor event (`u64::MAX` = none): per plugin
    /// instance, never process-wide (in-process tests run several plugins at once).
    editor_rev: Arc<AtomicU64>,
}

/// Wall clock in ms since the epoch.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl Cx {
    pub fn new(
        env: Env,
        secrets: Arc<dyn SecretStore>,
        clock: Arc<dyn Fn() -> u64 + Send + Sync>,
        out: Out,
    ) -> Self {
        Cx {
            env: Arc::new(env),
            secrets,
            clock,
            out,
            waiters: Arc::default(),
            rid: Arc::default(),
            hello: Arc::default(),
            serial: Arc::default(),
            editor_rev: Arc::new(AtomicU64::new(u64::MAX)),
        }
    }

    /// Records the built-in editor's `rev` (`None` = forget it).
    pub fn set_editor_rev(&self, rev: Option<u64>) {
        self.editor_rev
            .store(rev.unwrap_or(u64::MAX), Ordering::SeqCst);
    }

    /// Revision the host last reported, while cap `editor_builtin` is on.
    pub fn editor_rev(&self) -> Option<u64> {
        let r = self.editor_rev.load(Ordering::SeqCst);
        (r != u64::MAX && self.has_cap(palette_core::proto::CAP_EDITOR_BUILTIN)).then_some(r)
    }

    pub fn now_ms(&self) -> u64 {
        (self.clock)()
    }

    pub fn hello(&self) -> Hello {
        self.hello.read().map(|h| h.clone()).unwrap_or_default()
    }

    pub fn has_cap(&self, cap: &str) -> bool {
        self.hello().caps.iter().any(|c| c == cap)
    }

    /// Sends any message (editor updates, ids-less errors).
    pub fn send(&self, msg: &PluginMsg) {
        self.out.send(msg);
    }

    /// Fire-and-forget effect.
    pub fn effect(&self, effect: Effect) {
        self.out.send(&PluginMsg::Effect { rid: None, effect });
    }

    /// Effect with a `rid`; waits up to `timeout` for `effect_result`. `Ok(value)` when the host
    /// says ok (absent value = `None`), `Err` on `ok:false` or timeout.
    pub fn effect_wait(
        &self,
        effect: Effect,
        timeout: Duration,
    ) -> Result<Option<serde_json::Value>, String> {
        let rid = format!("r{}", self.rid.fetch_add(1, Ordering::Relaxed) + 1);
        let (tx, rx) = mpsc::channel();
        if let Ok(mut w) = self.waiters.lock() {
            w.insert(rid.clone(), tx);
        }
        let name = effect.name();
        self.out.send(&PluginMsg::Effect {
            rid: Some(rid.clone()),
            effect,
        });
        let r = rx.recv_timeout(timeout);
        if let Ok(mut w) = self.waiters.lock() {
            w.remove(&rid);
        }
        r.unwrap_or_else(|_| Err(format!("host did not answer {name}")))
    }

    fn resolve(&self, rid: &str, r: Result<Option<serde_json::Value>, String>) {
        let tx = self.waiters.lock().ok().and_then(|mut w| w.remove(rid));
        if let Some(tx) = tx {
            let _ = tx.send(r);
        }
    }

    /// Runs `f` on the serial thread, after the `editor` / `event` messages already queued (state
    /// those handlers own, e.g. the braindump editor). Without a running loop, or after
    /// shutdown, `f` runs here.
    pub fn on_serial(&self, f: impl FnOnce(&Cx) + Send + 'static) {
        let tx = self.serial.lock().ok().and_then(|s| s.clone());
        match tx {
            Some(tx) => {
                if let Err(mpsc::SendError(Serial::Run(f))) = tx.send(Serial::Run(Box::new(f))) {
                    f(self);
                }
            }
            None => f(self),
        }
    }

    /// [`on_serial`](Self::on_serial) and waits ≤ `timeout` for its answer.
    pub fn on_serial_wait<T: Send + 'static>(
        &self,
        timeout: Duration,
        f: impl FnOnce(&Cx) -> T + Send + 'static,
    ) -> Result<T, String> {
        let (tx, rx) = mpsc::channel();
        self.on_serial(move |cx| {
            let _ = tx.send(f(cx));
        });
        rx.recv_timeout(timeout)
            .map_err(|_| "busy: try again in a moment".to_string())
    }

    pub fn settings(&self) -> Settings {
        Settings::load(&self.env)
    }

    /// The repository in use, or [`config::NO_REPO`].
    pub fn repo(&self) -> Result<String, String> {
        self.settings().repo().ok_or_else(|| config::NO_REPO.into())
    }

    /// The GitHub token (env, then keyring).
    pub fn token(&self) -> Result<String, String> {
        token::token(self.env.token.as_deref(), self.secrets.as_ref())
    }

    /// A client for the repository in use.
    pub fn gh(&self) -> Result<Client, String> {
        let token = self.token()?;
        let repo = self.repo()?;
        Ok(Client::new(&self.env.api, &token, &repo))
    }

    /// A client for `repo` (login check, repo switcher).
    pub fn gh_for(&self, repo: &str) -> Result<Client, String> {
        Ok(Client::new(&self.env.api, &self.token()?, repo))
    }
}

/// The answering side of one request.
pub struct Req {
    id: u64,
    out: Out,
    finished: AtomicBool,
    cancelled: Arc<AtomicBool>,
    sent_items: AtomicUsize,
}

impl Req {
    fn new(id: u64, out: Out, cancelled: Arc<AtomicBool>) -> Self {
        Req {
            id,
            out,
            finished: AtomicBool::new(false),
            cancelled,
            sent_items: AtomicUsize::new(0),
        }
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    /// Whether a terminal message went out.
    pub fn is_finished(&self) -> bool {
        self.finished.load(Ordering::Relaxed)
    }

    fn send(&self, msg: PluginMsg) {
        if self.is_finished() || self.is_cancelled() {
            return;
        }
        if msg.is_terminal() {
            self.finished.store(true, Ordering::Relaxed);
        }
        self.out.send(&msg);
    }

    /// `items` (`replace:false`). Capped at 500 items per request in total.
    pub fn items(&self, items: Vec<Item>, more: bool) {
        self.items_full(items, more, false, None);
    }

    /// `items` with every field.
    pub fn items_full(
        &self,
        mut items: Vec<Item>,
        more: bool,
        replace: bool,
        empty_text: Option<String>,
    ) {
        let before = if replace {
            self.sent_items.store(0, Ordering::Relaxed);
            0
        } else {
            self.sent_items.load(Ordering::Relaxed)
        };
        items.truncate(proto::MAX_ITEMS.saturating_sub(before));
        self.sent_items
            .store(before + items.len(), Ordering::Relaxed);
        self.send(PluginMsg::Items {
            id: self.id,
            items,
            more,
            replace,
            empty_text,
        });
    }

    pub fn prompt(&self, title: &str, action: &str, item: Option<String>, steps: Vec<PromptStep>) {
        self.send(PluginMsg::Prompt {
            id: self.id,
            title: title.into(),
            action: action.into(),
            item,
            steps,
        });
    }

    pub fn detail(&self, title: &str, text: &str, md: bool) {
        self.send(PluginMsg::Detail {
            id: self.id,
            title: title.into(),
            text: text.into(),
            format: if md {
                DetailFormat::Md
            } else {
                DetailFormat::Plain
            },
        });
    }

    pub fn cli_out(&self, stream: Stream, text: &str) {
        self.send(PluginMsg::CliOut {
            id: self.id,
            stream,
            text: text.into(),
        });
    }

    pub fn done(&self, toast: Option<String>) {
        self.send(PluginMsg::Done {
            id: self.id,
            code: None,
            toast,
        });
    }

    pub fn done_code(&self, code: i32) {
        self.send(PluginMsg::Done {
            id: self.id,
            code: Some(code),
            toast: None,
        });
    }

    pub fn error(&self, message: &str) {
        self.send(PluginMsg::Error {
            id: Some(self.id),
            message: message.into(),
        });
    }

    /// Effect tied to nothing (same as [`Cx::effect`]); sent even after the terminal message.
    pub fn effect(&self, effect: Effect) {
        if !self.is_cancelled() {
            self.out.send(&PluginMsg::Effect { rid: None, effect });
        }
    }

    fn finish(&self, r: Result<(), String>) {
        match r {
            Err(e) => self.error(&e),
            Ok(()) => self.done(None),
        }
    }
}

/// `ready.contribute` builder.
pub type ContributeFn = Box<dyn Fn(&Cx) -> Option<Contribute> + Send + Sync>;

/// How the loop is set up (tests swap every part).
pub struct Setup {
    pub env: Env,
    pub secrets: Arc<dyn SecretStore>,
    pub clock: Arc<dyn Fn() -> u64 + Send + Sync>,
    pub modes: Vec<(&'static str, Box<dyn KMode>)>,
    /// `ready.contribute` (called once, on `hello`).
    pub contribute: ContributeFn,
    /// `cli` handler.
    pub cli: CliFn,
}

/// Set by `magic-palette --mock`: the plugin never touches the OS keyring (in-memory store).
pub const MOCK_ENV: &str = "MAGIC_PALETTE_MOCK";

/// The keyring for this run: in memory under [`MOCK_ENV`], else the OS one.
pub fn secrets_for(mock: bool) -> Arc<dyn SecretStore> {
    if mock {
        Arc::new(token::MemStore::with(&[]))
    } else {
        Arc::from(token::os_store())
    }
}

impl Setup {
    /// Real environment, OS keyring (in memory under [`MOCK_ENV`]), wall clock, the full table.
    pub fn from_os() -> Self {
        Setup {
            env: Env::from_os(),
            secrets: secrets_for(std::env::var_os(MOCK_ENV).is_some_and(|v| !v.is_empty())),
            clock: Arc::new(now_ms),
            modes: modes_table(),
            contribute: Box::new(modes::contribute::ready),
            cli: Box::new(crate::cli::run),
        }
    }
}

/// `magic-palette --plugin kaihuman`: serves stdin/stdout until `shutdown` or EOF.
pub fn run() -> i32 {
    let stdin = std::io::stdin();
    serve(stdin.lock(), std::io::stdout(), Setup::from_os())
}

enum Serial {
    Editor(EditorMsg),
    Event(EventName),
    Run(SerialFn),
}

/// Work queued on the serial thread ([`Cx::on_serial`]).
pub type SerialFn = Box<dyn FnOnce(&Cx) + Send>;

/// The loop. Returns the exit code (0 after `shutdown` or EOF).
pub fn serve(input: impl BufRead, output: impl Write + Send + 'static, setup: Setup) -> i32 {
    let out = Out::new(output);
    let cx = Cx::new(setup.env, setup.secrets, setup.clock, out.clone());
    let modes: Arc<Vec<(&'static str, Box<dyn KMode>)>> = Arc::new(setup.modes);
    let ids: Arc<Vec<&'static str>> = Arc::new(modes.iter().map(|(id, _)| *id).collect());
    let cli = Arc::new(setup.cli);
    let mut inflight: HashMap<u64, Arc<AtomicBool>> = HashMap::new();
    let mut workers: Vec<std::thread::JoinHandle<()>> = Vec::new();

    let (stx, srx) = mpsc::channel::<Serial>();
    if let Ok(mut s) = cx.serial.lock() {
        *s = Some(stx.clone());
    }
    let serial = {
        let (cx, modes) = (cx.clone(), modes.clone());
        std::thread::spawn(move || {
            for msg in srx {
                if let Serial::Run(f) = msg {
                    f(&cx);
                    continue;
                }
                for (_, m) in modes.iter() {
                    match &msg {
                        Serial::Editor(ev) => m.editor(&cx, ev),
                        Serial::Event(name) => m.event(&cx, *name),
                        Serial::Run(_) => {}
                    }
                }
            }
            for (_, m) in modes.iter() {
                m.shutdown(&cx);
            }
        })
    };

    for line in input.lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let msg = match proto::decode_host(&line) {
            Ok(m) => m,
            Err(e) => {
                out.send(&PluginMsg::Error {
                    id: None,
                    message: format!("kaihuman: bad message: {e}"),
                });
                continue;
            }
        };
        inflight.retain(|_, c| Arc::strong_count(c) > 1);
        workers.retain(|w| !w.is_finished());
        match msg {
            HostMsg::Hello {
                host,
                locale,
                dirs,
                caps,
                ..
            } => {
                if let Ok(mut h) = cx.hello.write() {
                    *h = Hello {
                        host,
                        locale,
                        dirs: Some(dirs),
                        caps,
                    };
                }
                let contribute = (setup.contribute)(&cx);
                out.send(&PluginMsg::Ready {
                    v: proto::VERSION,
                    contribute,
                });
            }
            HostMsg::EffectResult {
                rid,
                ok,
                value,
                error,
            } => {
                let r = if ok {
                    Ok(value)
                } else {
                    Err(error.unwrap_or_else(|| "effect failed".into()))
                };
                cx.resolve(&rid, r);
            }
            HostMsg::Cancel { id } => {
                if let Some(c) = inflight.get(&id) {
                    c.store(true, Ordering::Relaxed);
                }
            }
            HostMsg::Editor {
                view,
                event,
                text,
                key,
                item,
                ext,
            } => {
                let _ = stx.send(Serial::Editor(EditorMsg {
                    view,
                    event,
                    text,
                    key,
                    item,
                    rev: ext.rev,
                }));
            }
            HostMsg::Event { name } => {
                let _ = stx.send(Serial::Event(name));
            }
            HostMsg::Shutdown => break,
            msg => {
                let Some(id) = msg.request_id() else { continue };
                let cancelled = Arc::new(AtomicBool::new(false));
                inflight.insert(id, cancelled.clone());
                let req = Req::new(id, out.clone(), cancelled);
                let (cx, modes, ids, cli) = (cx.clone(), modes.clone(), ids.clone(), cli.clone());
                workers.push(std::thread::spawn(move || {
                    let r = dispatch(&cx, &req, &modes, &ids, &cli, msg);
                    req.finish(r);
                }));
            }
        }
    }
    drop(stx);
    // The last sender: the serial thread drains its queue, runs the shutdown hooks and ends.
    if let Ok(mut s) = cx.serial.lock() {
        s.take();
    }
    // Shutdown hooks run after every queued editor/event message.
    let _ = serial.join();
    for w in workers {
        let _ = w.join();
    }
    0
}

/// `cli` handler.
pub type CliFn = Box<dyn Fn(&Cx, &Req, &CliReq) -> Result<(), String> + Send + Sync>;

fn find<'a>(modes: &'a [(&'static str, Box<dyn KMode>)], id: &str) -> Option<&'a dyn KMode> {
    modes
        .iter()
        .find(|(m, _)| *m == id)
        .map(|(_, m)| m.as_ref())
}

fn dispatch(
    cx: &Cx,
    req: &Req,
    modes: &[(&'static str, Box<dyn KMode>)],
    ids: &[&str],
    cli: &CliFn,
    msg: HostMsg,
) -> Result<(), String> {
    match msg {
        HostMsg::Query {
            mode,
            text,
            submit,
            main,
            ..
        } => {
            let m = find(modes, &mode).ok_or_else(|| format!("kaihuman: unknown mode {mode}"))?;
            m.query(
                cx,
                req,
                &Query {
                    mode,
                    text,
                    submit,
                    main,
                },
            )
        }
        HostMsg::Children { item, .. } => {
            let (mode, rest) =
                split_item(&item, ids).ok_or_else(|| format!("kaihuman: unknown item {item}"))?;
            find(modes, mode)
                .ok_or_else(|| format!("kaihuman: unknown mode {mode}"))?
                .children(cx, req, rest)
        }
        HostMsg::Action {
            action,
            item,
            inputs,
            ..
        } => {
            // Follow-ups of prompts sent while answering a `cli` request (e.g. `login --paste`).
            if action.starts_with("cli-") {
                let act = Act {
                    action,
                    item,
                    inputs,
                };
                return crate::cli::action(cx, req, &act);
            }
            let routed = item.as_deref().and_then(|i| split_item(i, ids));
            let (mode, item) = match routed {
                Some((m, rest)) => (m, Some(rest.to_string())),
                None => ("actions", item),
            };
            find(modes, mode)
                .ok_or_else(|| format!("kaihuman: unknown mode {mode}"))?
                .action(
                    cx,
                    req,
                    &Act {
                        action,
                        item,
                        inputs,
                    },
                )
        }
        HostMsg::Cli { argv, tty, cwd, .. } => cli(cx, req, &CliReq { argv, tty, cwd }),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_matches_the_mode_ids() {
        let t = modes_table();
        let ids: Vec<&str> = t.iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, MODE_IDS);
    }

    #[test]
    fn item_ids_route_by_known_prefix() {
        assert_eq!(item_id("ideas", "a:b"), "ideas:a:b");
        assert_eq!(split_item("ideas:a:b", MODE_IDS), Some(("ideas", "a:b")));
        assert_eq!(split_item("sync-now", MODE_IDS), None);
        assert_eq!(split_item("nope:x", MODE_IDS), None);
    }
}
