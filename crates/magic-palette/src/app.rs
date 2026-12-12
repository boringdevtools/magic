//! Glue: shell events → engine → `UiModel` → ui document; engine outputs → effects, hide, plugins.
//!
//! Threads never touch the engine: mode sinks and the plugin host send into a relay that forwards
//! to [`App`]'s channel and wakes the shell; socket commands queue up the same way. Everything is
//! applied on the shell thread inside [`Handler::event`]. The document stays resolved while hidden.
//! Plugins (and their caches) load on the first wake after the first frame, so show → frame never
//! waits for a child process.
//!
//! Owner: T1.7 (docs/plans/palette-3-plan.md).

use std::collections::{BTreeMap, VecDeque};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use palette_core::engine::state::{Engine, GlobalAction, Out};
use palette_core::host::registry;
use palette_core::host::{Host, HostConfig};
use palette_core::model::{Key, PaletteKey, UiModel};
use palette_core::modes::{Answer, Links, Mode, builtins};
use palette_core::paths::Paths;
use palette_core::proto::{Contribute, EditorEvent, Effect, EventName, HostMsg, PluginMsg};
use palette_core::settings::Settings;
use palette_core::sock::{Cmd, Request};

use crate::shell::toplevel::{EditorWindow, editor_argv, editor_command};
use crate::shell::{Flow, Handler, Shell, ShellEvent, Surface, Toplevel, Wake};
use crate::ui::doc::{PaletteDoc, Snapshot};
use crate::ui::editor::{Out as EditorOut, file_for};
use crate::ui::theme::Theme;

/// Runs an effect; `Ok(value)` becomes `effect_result{ok:true, value}` when the effect had a `rid`.
pub trait Fx {
    fn run(&mut self, mode: &str, effect: &Effect) -> Result<Option<serde_json::Value>, String>;
    /// `run_background` with a `rid`: the app runs it on a thread and answers `{code, last_stderr}`
    /// itself (real effects only; recorders keep the default).
    fn answers_background(&self) -> bool {
        false
    }
}

/// Records effects instead of running them (tests, `--dry`).
#[derive(Clone, Default)]
pub struct RecordFx(pub Arc<Mutex<Vec<(String, Effect)>>>);

impl Fx for RecordFx {
    fn run(&mut self, mode: &str, effect: &Effect) -> Result<Option<serde_json::Value>, String> {
        self.0
            .lock()
            .unwrap()
            .push((mode.to_string(), effect.clone()));
        Ok(None)
    }
}

/// Socket commands waiting for the shell thread.
pub type Queue = Arc<Mutex<VecDeque<Request>>>;

pub struct AppConfig {
    pub paths: Paths,
    pub settings: Settings,
    pub fx: Box<dyn Fx>,
    /// Start enabled plugins (off in tests that only drive built-ins).
    pub plugins: bool,
    /// `magic-palette` for bundled plugins.
    pub exe: Option<std::path::PathBuf>,
    pub debug: bool,
}

/// Wakes the shell at the engine's next debounce deadline.
struct Timer {
    slot: Arc<(Mutex<Option<Instant>>, Condvar)>,
}

impl Timer {
    fn new(waker: Arc<dyn Wake>) -> Timer {
        let slot: Arc<(Mutex<Option<Instant>>, Condvar)> = Arc::default();
        let s = slot.clone();
        std::thread::spawn(move || {
            let (m, cv) = &*s;
            let mut g = m.lock().unwrap();
            loop {
                match *g {
                    None => g = cv.wait(g).unwrap(),
                    Some(at) => {
                        let now = Instant::now();
                        if now >= at {
                            *g = None;
                            waker.wake();
                        } else {
                            g = cv.wait_timeout(g, at - now).unwrap().0;
                        }
                    }
                }
            }
        });
        Timer { slot }
    }

    fn arm(&self, at: Option<Instant>) {
        let (m, cv) = &*self.slot;
        let mut g = m.lock().unwrap();
        if *g != at {
            *g = at;
            cv.notify_one();
        }
    }
}

/// Measurements for tests and `--debug`.
#[derive(Debug, Clone, Default)]
pub struct Report {
    /// Socket `sent_at` → palette redraw requested, per show (ms, wall clock).
    pub show_ms: Vec<u64>,
    /// Shell-side: request handled → redraw requested, per show.
    pub show_local: Vec<Duration>,
}

pub struct App {
    engine: Engine,
    doc: PaletteDoc,
    model: UiModel,
    host: Option<Host>,
    fx: Box<dyn Fx>,
    rx: Receiver<Answer>,
    relay: Sender<Answer>,
    queue: Queue,
    timer: Timer,
    waker: Arc<dyn Wake>,
    paths: Paths,
    settings: Settings,
    contributes: BTreeMap<String, Contribute>,
    want_plugins: bool,
    plugins_loaded: bool,
    load_pending: bool,
    exe: Option<std::path::PathBuf>,
    debug: bool,
    /// The open editor view (T3.3: `$EDITOR` in a terminal), if any.
    editor: Option<OpenEditor>,
    /// `[[view]] window` of every enabled plugin, by `plugin.view`: the editor window's title
    /// (compositor float rules match it) and size.
    windows: std::collections::HashMap<String, palette_core::manifest::WindowDecl>,
    pub report: Report,
}

/// An editor view in a terminal and the plugin that owns it.
struct OpenEditor {
    /// Plugin name (editor messages are tagged with it).
    plugin: String,
    view: String,
    win: EditorWindow,
}

/// Editor window size (kaihuman braindump window `inner_size(760.0, 520.0)`).
const EDITOR_W: u32 = 760;
const EDITOR_H: u32 = 520;

/// Forward `rx` into `tx`, waking the shell after each answer.
fn relay(rx: Receiver<Answer>, tx: Sender<Answer>, waker: Arc<dyn Wake>) {
    std::thread::spawn(move || {
        for a in rx {
            if tx.send(a).is_err() {
                break;
            }
            waker.wake();
        }
    });
}

impl App {
    pub fn new(cfg: AppConfig, waker: Arc<dyn Wake>, queue: Queue) -> Result<App> {
        let links = cfg.settings.links(&[]);
        let modes: Vec<Box<dyn Mode>> = builtins(&cfg.paths, &links)
            .into_iter()
            .filter(|m| cfg.settings.mode_enabled(&m.meta().id))
            .collect();
        let mut engine = Engine::new(modes, Some(cfg.paths.recents_file()));
        engine.set_links(&links);
        let (tx, rx) = channel();
        let (relay_tx, relay_rx) = channel();
        relay(relay_rx, tx, waker.clone());
        engine.set_sink_sender(relay_tx.clone());
        let theme = match cfg.settings.theme.as_deref() {
            Some("light") => Theme::Light,
            _ => Theme::Dark,
        };
        let doc = PaletteDoc::new(theme, 1.0)?;
        Ok(App {
            engine,
            doc,
            model: UiModel::default(),
            host: None,
            fx: cfg.fx,
            rx,
            relay: relay_tx,
            queue,
            timer: Timer::new(waker.clone()),
            waker,
            paths: cfg.paths,
            settings: cfg.settings,
            contributes: BTreeMap::new(),
            want_plugins: cfg.plugins,
            plugins_loaded: false,
            load_pending: false,
            exe: cfg.exe,
            debug: cfg.debug,
            editor: None,
            windows: Default::default(),
            report: Report::default(),
        })
    }

    /// Queue a socket command as if it came over the socket (handled on the next wake).
    pub fn enqueue(&self, cmd: Cmd) {
        self.queue.lock().unwrap().push_back(Request {
            cmd,
            sent_at_ms: palette_core::sock::now_ms(),
        });
    }

    pub fn snapshot(&mut self) -> Snapshot {
        self.doc.snapshot()
    }

    pub fn model(&self) -> &UiModel {
        &self.model
    }

    pub fn is_open(&self) -> bool {
        self.engine.is_open()
    }

    /// Stop plugin children (daemon exit).
    pub fn shutdown(&mut self) {
        if let Some(h) = &self.host {
            h.shutdown();
        }
    }

    fn links(&self) -> Links {
        let c: Vec<Contribute> = self.contributes.values().cloned().collect();
        self.settings.links(&c)
    }

    fn load_plugins(&mut self) {
        self.plugins_loaded = true;
        if !self.want_plugins || self.settings.plugins.enabled.is_empty() {
            return;
        }
        let (enabled, errors) = registry::enabled(&self.paths, &self.settings.plugins.enabled);
        for e in &errors {
            eprintln!("magic-palette: {}", e.message());
        }
        let mut actions = Vec::new();
        for e in &enabled {
            let m = &e.manifest;
            for v in &m.views {
                self.windows
                    .insert(format!("{}.{}", m.name, v.id), v.window.clone());
            }
            if let Some(first) = m.modes.first() {
                for a in &m.actions {
                    actions.push(GlobalAction {
                        mode: format!("{}.{}", m.name, first.id),
                        id: a.id.clone(),
                        title: a.title.clone(),
                        subtitle: None,
                    });
                }
            }
        }
        let mut cfg = HostConfig::new(self.paths.clone());
        cfg.bundled_exe = self.exe.clone();
        cfg.debug = self.debug;
        let (host, modes) = Host::build(&cfg, enabled, &self.relay);
        for m in modes {
            self.engine.add_mode(m);
        }
        self.engine.set_actions(actions);
        if self.engine.is_open() {
            host.broadcast(&HostMsg::Event {
                name: EventName::Show,
            });
        }
        self.host = Some(host);
        if let Some(e) = errors.first() {
            self.engine.answer(Answer {
                mode: String::new(),
                msg: PluginMsg::Error {
                    id: None,
                    message: e.message(),
                },
            });
        }
    }

    fn broadcast(&self, name: EventName) {
        if let Some(h) = &self.host {
            h.broadcast(&HostMsg::Event { name });
        }
    }

    fn show(&mut self, shell: &mut dyn Shell, sent_at_ms: Option<u64>) {
        let t = Instant::now();
        if !self.engine.is_open() {
            self.engine.show();
        }
        self.render(shell, true);
        if let Err(e) = shell.show() {
            eprintln!("magic-palette: show: {e:#}");
            self.engine.hide();
            return;
        }
        shell.redraw(Surface::Palette);
        self.report.show_local.push(t.elapsed());
        if let Some(s) = sent_at_ms {
            let ms = palette_core::sock::now_ms().saturating_sub(s);
            self.report.show_ms.push(ms);
            if self.debug {
                eprintln!("magic-palette: show {ms} ms after the request");
            }
        }
        self.broadcast(EventName::Show);
        if !self.plugins_loaded {
            // After the first frame: the next wake loads them.
            self.load_pending = true;
            self.waker.wake();
        }
    }

    fn hide(&mut self, shell: &mut dyn Shell) {
        if self.engine.is_open() {
            self.engine.hide();
        }
        shell.hide();
        self.broadcast(EventName::Hide);
    }

    /// Apply the model to the document when it changed (or `force`), request a frame.
    fn render(&mut self, shell: &mut dyn Shell, force: bool) {
        let m = self.engine.model();
        if force || m != self.model {
            self.doc.apply(&m);
            self.model = m;
            if shell.visible() {
                shell.redraw(Surface::Palette);
            }
        }
    }

    fn command(&mut self, shell: &mut dyn Shell, r: Request) -> Flow {
        match r.cmd {
            Cmd::Toggle if self.engine.is_open() && shell.visible() => self.hide(shell),
            Cmd::Toggle | Cmd::Show => self.show(shell, Some(r.sent_at_ms)),
            Cmd::Hide => self.hide(shell),
            Cmd::Quit => return Flow::Exit,
            Cmd::Open(view) => self.open_view(&view),
            // E7 wires it (palette-editor-plan).
            Cmd::Edit { path, .. } => eprintln!("magic-palette: edit {path}: not supported yet"),
        }
        Flow::Continue
    }

    fn outputs(&mut self, shell: &mut dyn Shell) {
        for _ in 0..8 {
            let outs = self.engine.take_out();
            if outs.is_empty() {
                return;
            }
            for o in outs {
                match o {
                    Out::Hide => self.hide(shell),
                    Out::Effect {
                        mode,
                        rid: Some(rid),
                        effect: Effect::RunBackground { argv, notify },
                    } if self.fx.answers_background()
                        && let Some(p) = self.host.as_ref().and_then(|h| h.plugin(&mode)) =>
                    {
                        // The plugin waits for the outcome: answer from the worker thread.
                        let p = p.clone();
                        std::thread::spawn(move || {
                            let msg = match palette_core::fx::bg::run_background(&argv, notify) {
                                Ok(o) => HostMsg::EffectResult {
                                    rid,
                                    ok: true,
                                    value: Some(serde_json::json!({
                                        "code": o.code,
                                        "last_stderr": o.last_stderr,
                                    })),
                                    error: None,
                                },
                                Err(e) => {
                                    eprintln!("magic-palette: run_background: {e}");
                                    HostMsg::EffectResult {
                                        rid,
                                        ok: false,
                                        value: None,
                                        error: Some(e),
                                    }
                                }
                            };
                            p.send(msg);
                        });
                    }
                    Out::Effect { mode, rid, effect } => {
                        let r = self.fx.run(&mode, &effect);
                        if let Err(e) = &r {
                            eprintln!("magic-palette: {}: {e}", effect.name());
                        }
                        if let (Some(rid), Some(h)) = (rid, &self.host) {
                            let (ok, value, error) = match r {
                                Ok(v) => (true, v, None),
                                Err(e) => (false, None, Some(e)),
                            };
                            h.send(
                                &mode,
                                HostMsg::EffectResult {
                                    rid,
                                    ok,
                                    value,
                                    error,
                                },
                            );
                        }
                    }
                    Out::OpenView { view } => self.open_view(&view),
                    Out::EffectResult { mode, rid } => {
                        if let Some(h) = &self.host {
                            h.send(
                                &mode,
                                HostMsg::EffectResult {
                                    rid,
                                    ok: true,
                                    value: None,
                                    error: None,
                                },
                            );
                        }
                    }
                    Out::Editor { mode, msg } => self.editor_msg(shell, &mode, msg),
                }
            }
        }
    }

    /// `open <view>` / `open_view`: ask the owner to open it (`editor.open`). `plugin.view`
    /// goes to that plugin; a bare view to every plugin (plugins ignore views not theirs).
    fn open_view(&mut self, view: &str) {
        let Some(h) = &self.host else {
            eprintln!("magic-palette: open {view}: no plugins loaded");
            return;
        };
        let msg = |v: &str| HostMsg::Editor {
            view: v.to_string(),
            event: EditorEvent::Open,
            text: None,
            key: None,
            item: None,
            ext: Default::default(),
        };
        match view.split_once('.') {
            Some((plugin, v)) if h.plugin(plugin).is_some() => {
                h.send(plugin, msg(v));
            }
            _ => h.broadcast(&msg(view)),
        }
    }

    /// Plugin `editor` message: open the editor with its text, or push new text into it.
    /// `status` and the switcher `list` have no place in a foreign editor (spike section 4:
    /// the `d` mode actions stand in for them).
    fn editor_msg(&mut self, shell: &mut dyn Shell, mode: &str, msg: PluginMsg) {
        let PluginMsg::Editor { view, text, .. } = msg else {
            return;
        };
        let plugin = mode.split('.').next().unwrap_or(mode).to_string();
        if let Some(ed) = &self.editor
            && ed.plugin == plugin
            && ed.view == view
            && !ed.win.done()
        {
            if let Some(t) = text {
                match ed.win.set_text(&t) {
                    Ok(Some(toast)) => eprintln!("magic-palette: {toast}"),
                    Err(e) => eprintln!("magic-palette: editor: {e:#}"),
                    Ok(None) => {}
                }
            }
            return;
        }
        let Some(text) = text else { return };
        if let Some(old) = self.editor.take() {
            old.win.close();
        }
        // The manifest's window title, not the message's (that one names the text): float
        // rules such as `title:^(kaihuman-braindump)$` match the window title.
        let spec = match self.windows.get(&format!("{plugin}.{view}")) {
            Some(w) => Toplevel {
                title: w.title.clone(),
                width: w.width,
                height: w.height,
                min: (0, 0),
            },
            None => Toplevel {
                title: format!("{plugin}-{view}"),
                width: EDITOR_W,
                height: EDITOR_H,
                min: (0, 0),
            },
        };
        let env = |k: &str| std::env::var(k).ok();
        let term = palette_core::fx::term::terminal_argv(
            self.settings.terminal.as_deref(),
            env("TERMINAL").as_deref(),
            &palette_core::fx::term::on_path,
        )
        .unwrap_or_default();
        let editor = editor_command(env("VISUAL").as_deref(), env("EDITOR").as_deref());
        let file = file_for(&self.paths.state, &format!("{plugin}.{view}"));
        let argv = editor_argv(&term, &spec, &editor, &file);
        // The palette holds the keyboard while up: hide it first (kaihuman open_braindump).
        self.hide(shell);
        let _ = shell.open_toplevel(&spec);
        match EditorWindow::open(&view, &spec, &file, &text, &argv, self.waker.clone()) {
            Ok(win) => self.editor = Some(OpenEditor { plugin, view, win }),
            Err(e) => eprintln!("magic-palette: editor: {e:#}"),
        }
    }

    /// Forward the editor's debounced changes and its final text to the owning plugin.
    fn editor_events(&mut self, shell: &mut dyn Shell) {
        let Some(ed) = &self.editor else { return };
        let mut closed = false;
        for o in ed.win.events() {
            let (event, text) = match o {
                EditorOut::Changed(t) => (EditorEvent::Changed, t),
                EditorOut::Hidden(t) => {
                    closed = true;
                    (EditorEvent::Hidden, t)
                }
            };
            if let Some(h) = &self.host {
                h.send(
                    &ed.plugin,
                    HostMsg::Editor {
                        view: ed.view.clone(),
                        event,
                        text: Some(text),
                        key: None,
                        item: None,
                        ext: Default::default(),
                    },
                );
            }
        }
        if closed {
            self.editor = None;
            shell.close_toplevel();
        }
    }

    fn answers(&mut self) {
        while let Ok(a) = self.rx.try_recv() {
            if let PluginMsg::Ready { contribute, .. } = &a.msg {
                let c = contribute.clone().unwrap_or_default();
                self.contributes.insert(a.mode.clone(), c);
                let links = self.links();
                self.engine.set_links(&links);
                continue;
            }
            self.engine.answer(a);
        }
    }
}

impl Handler for App {
    fn event(&mut self, shell: &mut dyn Shell, ev: ShellEvent) -> Flow {
        match ev {
            ShellEvent::Wake => {
                let reqs: Vec<Request> = self.queue.lock().unwrap().drain(..).collect();
                for r in reqs {
                    if self.command(shell, r) == Flow::Exit {
                        return Flow::Exit;
                    }
                }
                if self.load_pending {
                    self.load_pending = false;
                    self.load_plugins();
                }
            }
            ShellEvent::Key(k) => {
                self.engine.key(k);
            }
            ShellEvent::Text(t) => self.engine.insert(&t),
            ShellEvent::Scroll(lines) => {
                let k = if lines > 0.0 { Key::Down } else { Key::Up };
                for _ in 0..(lines.abs().round() as usize).max(1) {
                    self.engine.key(PaletteKey::plain(k));
                }
            }
            ShellEvent::Outside => {
                self.hide(shell);
                return Flow::Continue;
            }
            ShellEvent::Resized { .. } => {
                self.doc.apply(&self.model.clone());
                shell.redraw(Surface::Palette);
            }
            // Mouse rows and IME preedit are drawn by the ui later; nothing in the engine.
            ShellEvent::Pointer { .. }
            | ShellEvent::Preedit { .. }
            | ShellEvent::ToplevelClosed => {}
        }
        self.editor_events(shell);
        self.answers();
        self.engine.poll();
        self.outputs(shell);
        if self.engine.is_open() {
            self.render(shell, false);
        } else if shell.visible() {
            shell.hide();
        }
        self.timer.arm(self.engine.next_deadline());
        Flow::Continue
    }

    fn document(&mut self, surface: Surface) -> Option<&mut blitz_dom::BaseDocument> {
        if surface != Surface::Palette {
            return None;
        }
        let d: &mut blitz_dom::BaseDocument = self.doc.document();
        Some(d)
    }
}

/// Keys as text for tests: `"enter"` → `ShellEvent::Key`.
pub fn key(s: &str) -> ShellEvent {
    ShellEvent::Key(s.parse().expect("key"))
}
