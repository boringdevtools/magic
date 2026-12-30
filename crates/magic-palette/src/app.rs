//! Glue: shell events → engine → `UiModel` → ui document; engine outputs → effects, hide, plugins.
//!
//! Threads never touch the engine: mode sinks and the plugin host send into a relay that forwards
//! to [`App`]'s channel and wakes the shell; socket commands queue up the same way. Everything is
//! applied on the shell thread inside [`Handler::event`]. The document stays resolved while hidden.
//! Plugins (and their caches) load on the first wake after the first frame, so show → frame never
//! waits for a child process.
//!
//! Owner: T1.7 (docs/plans/palette-3-plan.md).

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use palette_core::engine::state::{Engine, Out};
use palette_core::host::registry;
use palette_core::host::{Host, HostConfig};
use palette_core::model::{Key, PaletteKey, UiModel};
use palette_core::modes::{Answer, Links, Mode, Registry};
use palette_core::paths::Paths;
use palette_core::proto::{Contribute, EditorEvent, Effect, EventName, HostMsg, PluginMsg};
use palette_core::settings::{EditorChoice, Settings};
use palette_core::sock::{Cmd, Reply, Request};

use crate::editor_host::{self, Metrics, Out as HostOut};
use crate::shell::toplevel::{EditorWindow, editor_argv, editor_command};
use crate::shell::{
    Flow, Handler, ImeRect, Shell, ShellEvent, Surface, TOPLEVEL_MIN, Toplevel, Wake,
};
use crate::ui::doc::{PaletteDoc, Snapshot};
use crate::ui::edit_doc::{Chrome, EditDoc, EditSnap, Switcher};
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

/// `edit --wait` clients by (file path, request `sent_at_ms`): the request's window takes
/// them over and answers them when it closes.
pub type Waits = Arc<Mutex<HashMap<(PathBuf, u64), Vec<Sender<Reply>>>>>;

fn answer(waiters: Vec<Sender<Reply>>, reply: Reply) {
    for w in waiters {
        let _ = w.send(reply.clone());
    }
}

/// A status line for a file editor (the host takes it like a plugin `status`).
fn file_status(path: &Path, status: &str) -> PluginMsg {
    PluginMsg::Editor {
        view: path.display().to_string(),
        text: None,
        status: Some(status.to_string()),
        title: None,
        list: None,
        ext: Default::default(),
    }
}

/// Largest file `magic palette edit` loads (the editor's own text limit).
pub const EDIT_MAX: usize = palette_edit::MAX_TEXT;

/// Read a file for `edit`: missing = empty (created on the first save); too large or not UTF-8
/// = the reason.
pub fn load_edit_file(path: &Path) -> Result<String, String> {
    load_text(path, EDIT_MAX)
}

/// [`load_edit_file`] for files of at most `max` bytes.
pub(crate) fn load_text(path: &Path, max: usize) -> Result<String, String> {
    match std::fs::metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
        Err(e) => return Err(format!("{}: {e}", path.display())),
        Ok(m) if m.is_dir() => return Err(format!("{} is a directory", path.display())),
        Ok(m) if m.len() > max as u64 => {
            return Err(format!(
                "{}: too large ({} bytes, limit {} KiB)",
                path.display(),
                m.len(),
                max >> 10
            ));
        }
        Ok(_) => {}
    }
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    String::from_utf8(bytes).map_err(|_| format!("{}: not UTF-8 text", path.display()))
}

/// Write `text` next to `path` and rename it over (keeps the file's permissions).
/// A symlink is followed (the link stays, its target gets the text); the temp name is unique.
pub(crate) fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let tmp = path.with_file_name(format!(
        ".{}.{}-{nanos}.magic-edit",
        name.unwrap_or_default(),
        std::process::id()
    ));
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let mode = std::fs::metadata(&path).map_or(0o600, |m| m.permissions().mode() & 0o7777);
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&tmp)?;
    // The umask may have cut bits off the creation mode: set the exact one before any text.
    let done = f
        .set_permissions(std::fs::Permissions::from_mode(mode))
        .and_then(|_| f.write_all(text.as_bytes()))
        .and_then(|_| f.sync_all());
    drop(f);
    if let Err(e) = done {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    std::fs::rename(&tmp, &path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// (mtime, len) of a file on disk; `None` = missing.
pub(crate) type Stamp = Option<(std::time::SystemTime, u64)>;

pub(crate) fn disk_stamp(path: &Path) -> Stamp {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// The file changed behind our back: it exists now and differs from what we last saw.
pub(crate) fn changed_on_disk(recorded: Stamp, now: Stamp) -> bool {
    now.is_some() && now != recorded
}

const CHANGED_MSG: &str = "changed on disk; not saved (reopen to reload)";

/// The editor's `\n` text with the file's own line ends.
pub(crate) fn line_ends(text: &str, crlf: bool) -> String {
    if crlf {
        text.replace('\n', "\r\n")
    } else {
        text.to_string()
    }
}

/// Monotonic ms for the editor host; tests freeze it.
#[derive(Clone)]
struct Clock {
    epoch: Instant,
    fake: Option<Arc<AtomicU64>>,
}

impl Clock {
    fn now_ms(&self) -> u64 {
        match &self.fake {
            Some(f) => f.load(Ordering::SeqCst),
            None => self.epoch.elapsed().as_millis() as u64,
        }
    }

    fn instant(&self, ms: u64) -> Instant {
        let now = self.now_ms();
        Instant::now() + Duration::from_millis(ms.saturating_sub(now))
    }
}

#[path = "theme_app.rs"]
mod theme_app;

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
pub(crate) struct Timer {
    slot: Arc<(Mutex<Option<Instant>>, Condvar)>,
}

impl Timer {
    pub(crate) fn new(waker: Arc<dyn Wake>) -> Timer {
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

    pub(crate) fn arm(&self, at: Option<Instant>) {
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
    /// IME preedit shown in the input bar.
    preedit: String,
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
    theme: Theme,
    contributes: BTreeMap<String, Contribute>,
    want_plugins: bool,
    plugins_loaded: bool,
    load_pending: bool,
    exe: Option<std::path::PathBuf>,
    debug: bool,
    /// `MAGIC_PALETTE_TRACE=1`: one stderr line per rendered model (e2e tests wait on it).
    trace: bool,
    /// The open editor view (T3.3: `$EDITOR` in a terminal), if any.
    editor: Option<OpenEditor>,
    /// Plugins that answered `ready` (the host drops `editor` sends before that).
    ready: std::collections::HashSet<String>,
    /// `open plugin.view` waiting for that plugin's `ready`.
    pending_opens: Vec<(String, String)>,
    /// The open built-in editor window (palette-editor-plan), if any.
    builtin: Option<Builtin>,
    /// Kept between windows (building it costs more than a frame).
    edit_doc: Option<EditDoc>,
    clock: Clock,
    waits: Waits,
    /// Opened while visible: the `palette.toml` watcher polls only then.
    theme_gate: Option<Arc<crate::theme_live::Gate>>,
    /// `[[view]]` of every enabled plugin, by `plugin.view`: the editor window's title
    /// (compositor float rules match it), size, keys and syntax.
    views: HashMap<String, palette_core::manifest::ViewDecl>,
    /// Editor messages for plugins, recorded (tests drive no plugin process).
    #[cfg(test)]
    sent: Vec<(String, HostMsg)>,
    pub report: Report,
}

/// An editor view in a terminal and the plugin that owns it.
struct OpenEditor {
    /// Plugin name (editor messages are tagged with it).
    plugin: String,
    view: String,
    win: EditorWindow,
}

/// Who the built-in editor writes to.
enum Owner {
    /// A plugin view: events go to the plugin.
    Plugin { plugin: String, view: String },
    /// `magic palette edit <file>`: autosaved by the host.
    File {
        path: PathBuf,
        /// Last text written (LF line ends).
        saved: String,
        /// The file had CRLF line ends: written back with them.
        crlf: bool,
        /// `--wait` clients of the request that opened this window.
        waiters: Vec<Sender<Reply>>,
        /// The last save failed (status line; `--wait` gets it).
        error: Option<String>,
        /// The file's stamp at load / after our last save.
        stamp: Stamp,
    },
}

/// The built-in editor window.
struct Builtin {
    owner: Owner,
    host: editor_host::Host,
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
        let mut reg = Registry::new();
        palette_base::register(&mut reg, &cfg.paths, &cfg.settings.base);
        for p in palette_base::problems(&cfg.settings.base) {
            eprintln!("{p}");
        }
        for p in palette_base::quicklink_problems(&cfg.settings.quicklinks) {
            eprintln!("{p}");
        }
        if let Err(p) =
            palette_core::fx::type_text::PasteKey::parse(cfg.settings.input.paste_key.as_deref())
        {
            eprintln!("{p}");
        }
        let modes: Vec<Box<dyn Mode>> = reg
            .build(&cfg.paths, &links)
            .into_iter()
            .filter(|m| cfg.settings.mode_enabled(&m.meta().id))
            .collect();
        let mut engine = Engine::new(modes, Some(cfg.paths.recents_file()));
        engine.set_links(&links);
        // Plan palette-7 lane A: usage (frecency, pins), [alias] [prefix] [fallback].
        engine.set_usage_file(Some(
            cfg.paths.state.join(palette_core::engine::frecency::FILE),
        ));
        for p in engine.configure(&cfg.settings, false) {
            eprintln!("{}", p.text);
        }
        let (tx, rx) = channel();
        let (relay_tx, relay_rx) = channel();
        relay(relay_rx, tx, waker.clone());
        engine.set_sink_sender(relay_tx.clone());
        let theme = crate::theme_live::resolve(cfg.settings.theme.as_ref());
        let doc = PaletteDoc::new(&theme, 1.0)?;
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
            theme,
            contributes: BTreeMap::new(),
            want_plugins: cfg.plugins,
            plugins_loaded: false,
            load_pending: false,
            exe: cfg.exe,
            debug: cfg.debug,
            trace: std::env::var_os("MAGIC_PALETTE_TRACE").is_some_and(|v| v == "1"),
            editor: None,
            ready: Default::default(),
            pending_opens: Vec::new(),
            builtin: None,
            edit_doc: None,
            clock: Clock {
                epoch: Instant::now(),
                fake: None,
            },
            waits: Waits::default(),
            theme_gate: None,
            views: Default::default(),
            #[cfg(test)]
            sent: Vec::new(),
            report: Report::default(),
            preedit: String::new(),
        })
    }

    /// Lay out and paint a typical frame offscreen once (fonts, text shaping, glyph and style
    /// caches of the document), so the first `show` of a fresh daemon costs about what a warm one
    /// does. The shell's own renderer is still created on the first real paint.
    pub fn prewarm(&mut self) {
        let rows = (0..palette_core::model::MAX_ROWS)
            .map(|i| palette_core::model::Row {
                // Emoji and symbol glyphs load their fallback families (fontconfig) here, not
                // on the first `>s` key.
                title: format!("Prewarm row {i} — ÄÖÜ äöü ß 0123456789 ↵ › 😀 👍🏽 🇩🇪 ツ ₹ ∑ →"),
                subtitle: Some("subtitle · https://example.org/path?q=1".into()),
                section: (i == 0).then(|| "Section".into()),
                matched: vec![0, 1, 2],
                hint: Some("↵ open".into()),
                ..Default::default()
            })
            .collect();
        let m = UiModel {
            rows,
            selected: Some(0),
            status: Some("Status".into()),
            input: palette_core::model::Input {
                text: "prewarm".into(),
                cursor: 7,
                ..Default::default()
            },
            ..UiModel::default()
        };
        self.doc.apply(&m);
        #[cfg(target_os = "linux")]
        {
            let (w, h) = (crate::ui::theme::PANEL_W, crate::ui::theme::PANEL_H);
            let mut p = crate::shell::buffers::Painter::default();
            p.paint(self.doc.document(), w, h, 1.0);
        }
        let m = self.engine.model();
        self.doc.apply(&m);
        self.model = m;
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

    /// The built-in editor's drawn state, while its window is open.
    pub fn editor_snapshot(&mut self) -> Option<EditSnap> {
        self.builtin.as_ref()?;
        self.edit_doc.as_mut().map(EditDoc::snapshot)
    }

    /// The built-in editor's text, while its window is open.
    pub fn editor_text(&self) -> Option<String> {
        self.builtin.as_ref().map(|b| b.host.text())
    }

    /// Freeze the editor clock (tests); returns the handle to move it (ms).
    pub fn fake_clock(&mut self) -> Arc<AtomicU64> {
        let f = Arc::new(AtomicU64::new(0));
        self.clock.fake = Some(f.clone());
        f
    }

    /// `edit --wait` clients (the daemon's socket thread registers them).
    pub fn set_waits(&mut self, waits: Waits) {
        self.waits = waits;
    }

    pub fn set_theme_gate(&mut self, gate: Arc<crate::theme_live::Gate>) {
        self.theme_gate = Some(gate);
    }

    fn gate(&self, open: bool) {
        if let Some(g) = &self.theme_gate {
            g.set(open);
        }
    }

    pub fn model(&self) -> &UiModel {
        &self.model
    }

    pub fn is_open(&self) -> bool {
        self.engine.is_open()
    }

    /// Stop plugin children (daemon exit).
    pub fn shutdown(&mut self) {
        // Final text to the plugin / file, `--wait` clients answered (the shell is going away:
        // nothing left to draw).
        self.close_editors(&mut crate::shell::NullShell::default());
        if let Some(h) = &self.host {
            h.shutdown();
        }
    }

    fn links(&self) -> Links {
        let c: Vec<Contribute> = self.contributes.values().cloned().collect();
        self.settings.links(&c)
    }

    /// Parity G8 (REF `loadSettings` on every show): on `reload` (the `palette.toml` watcher or
    /// the socket) re-apply engines, assistants, tools, `[alias]`, `[prefix]` and `[fallback]`
    /// when they changed. Everything else still needs a daemon restart.
    fn reload_links(&mut self) {
        let Some(new) = crate::theme_live::read_settings(&self.paths.settings_file()) else {
            return;
        };
        if !take_live(&mut self.settings, new) {
            return;
        }
        let links = self.links();
        self.engine.set_links(&links);
        for p in self.engine.configure(&self.settings, true) {
            eprintln!("{}", p.text);
        }
    }

    fn load_plugins(&mut self) {
        self.load_plugin_modes();
        // Plugin modes are in: apply [alias] [prefix] [fallback] to them too (lane A).
        for p in self.engine.configure(&self.settings, true) {
            if p.plugin {
                eprintln!("{}", p.text);
            }
        }
    }

    fn load_plugin_modes(&mut self) {
        self.plugins_loaded = true;
        if !self.want_plugins || self.settings.plugins.enabled.is_empty() {
            return;
        }
        let (enabled, errors) = registry::enabled(&self.paths, &self.settings.plugins.enabled);
        for e in &errors {
            eprintln!("magic-palette: {}", e.message());
        }
        let mut actions = Vec::new();
        let mut frecency = Vec::new();
        for e in &enabled {
            let m = &e.manifest;
            frecency.extend(
                m.modes
                    .iter()
                    .filter(|d| d.frecency)
                    .map(|d| format!("{}.{}", m.name, d.id)),
            );
            for v in &m.views {
                self.views.insert(format!("{}.{}", m.name, v.id), v.clone());
            }
            actions.extend(registry::global_actions(m));
        }
        self.engine.set_frecency_modes(frecency);
        let mut cfg = HostConfig::new(self.paths.clone());
        cfg.bundled_exe = self.exe.clone();
        cfg.debug = self.debug;
        cfg.caps = host_caps(&self.settings);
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
        self.gate(true);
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

    /// Up / Down between the lines of a long text. The list keeps the keys while a row below the
    /// first is selected (Up), and gets them at the first and the last line.
    fn line_key(&mut self, k: PaletteKey) -> bool {
        let delta = match k.to_string().as_str() {
            "up" if self.model.first == 0 && self.model.selected.unwrap_or(0) == 0 => -1,
            "down" => 1,
            _ => return false,
        };
        if self.model.panel.is_some()
            || matches!(self.model.view, palette_core::model::View::Detail(_))
        {
            return false;
        }
        let Some(at) = self.doc.caret_line(delta) else {
            return false;
        };
        self.engine.set_cursor(at);
        true
    }

    /// IME composition drawn at the caret until commit (`Text`) or hide.
    fn set_preedit(&mut self, shell: &mut dyn Shell, text: &str) {
        if self.preedit == text {
            return;
        }
        self.preedit = text.to_string();
        // A masked prompt step never shows composed text either.
        if self.model.input.masked {
            self.doc
                .set_preedit(&"\u{2022}".repeat(text.chars().count()));
        } else {
            self.doc.set_preedit(text);
        }
        self.doc.apply(&self.model.clone());
        if shell.visible() {
            shell.redraw(Surface::Palette);
        }
    }

    fn hide(&mut self, shell: &mut dyn Shell) {
        self.set_preedit(shell, "");
        // the pointer is elsewhere when the palette shows again (no Leave event reaches here)
        self.doc.clear_hover();
        if self.engine.is_open() {
            self.engine.hide();
        }
        shell.hide();
        self.gate(false);
        self.broadcast(EventName::Hide);
    }

    /// Apply the model to the document when it changed (or `force`), request a frame.
    fn render(&mut self, shell: &mut dyn Shell, force: bool) {
        let m = self.engine.model();
        if force || m != self.model || self.doc.due(Instant::now()) {
            if m.input.masked != self.model.input.masked {
                shell.set_input_masked(m.input.masked);
            }
            self.doc.apply(&m);
            if self.trace {
                eprintln!("{}", trace_line(&m));
            }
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
            // A moved mode id (`kaihuman.usage` -> `usage`, palette_core idmap) opens that mode.
            Cmd::Open(view) if palette_core::engine::idmap::canonical(&view) != view => {
                if self.engine.open_mode(&view) {
                    self.show(shell, Some(r.sent_at_ms));
                } else {
                    self.open_view(&view);
                }
            }
            // `magic.<id>`: a built-in mode (`magic palette github open` = `magic.github`).
            Cmd::Open(view) if view.starts_with("magic.") => {
                if self.engine.open_mode(&view["magic.".len()..]) {
                    self.show(shell, Some(r.sent_at_ms));
                } else {
                    eprintln!("magic-palette: open {view}: no such built-in mode");
                }
            }
            Cmd::Open(view) => {
                // `open` on a daemon that never showed the palette (hotkey straight to the braindump).
                if !self.plugins_loaded {
                    self.load_pending = false;
                    self.load_plugins();
                }
                // `kaihuman.prompts` is a mode, `kaihuman.braindump` both: the window wins.
                if !self.views.contains_key(&view) && self.engine.open_mode(&view) {
                    self.show(shell, Some(r.sent_at_ms));
                } else {
                    self.open_view(&view);
                }
            }
            Cmd::Edit { path, title, .. } => {
                self.edit_file(shell, Path::new(&path), title, r.sent_at_ms)
            }
            Cmd::Reload => {
                self.reload_links();
                self.reload_theme(shell);
            }
            Cmd::Key(k) => return self.script_key(shell, &k),
            Cmd::Shot(p) => self.shot(&p),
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
            Some((plugin, v)) if self.ready.contains(plugin) => {
                h.send(plugin, msg(v));
            }
            // The host drops `editor` sends to a plugin that is not running yet: start it and
            // send on its `ready`.
            Some((plugin, v)) if let Some(p) = h.plugin(plugin) => {
                p.start();
                let want = (plugin.to_string(), v.to_string());
                if !self.pending_opens.contains(&want) {
                    self.pending_opens.push(want);
                }
            }
            _ => h.broadcast(&msg(view)),
        }
    }

    /// Plugin `editor` message: open the editor with its text, or push new text into it.
    /// `status` and the switcher `list` have no place in a foreign editor (spike section 4:
    /// the `d` mode actions stand in for them).
    fn editor_msg(&mut self, shell: &mut dyn Shell, mode: &str, msg: PluginMsg) {
        let PluginMsg::Editor { view, text, .. } = &msg else {
            return;
        };
        let (view, text) = (view.clone(), text.clone());
        let plugin = mode.split('.').next().unwrap_or(mode).to_string();
        if let Some(b) = &mut self.builtin
            && matches!(&b.owner, Owner::Plugin { plugin: p, view: v } if *p == plugin && *v == view)
        {
            let outs = b.host.plugin(&msg, self.clock.now_ms());
            self.host_outs(shell, outs);
            self.render_editor(shell);
            return;
        }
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
        self.close_editors(shell);
        // The manifest's window title, not the message's (that one names the text): float
        // rules such as `title:^(kaihuman-braindump)$` match the window title.
        let decl = self.views.get(&format!("{plugin}.{view}")).cloned();
        let mut spec = match &decl {
            Some(d) => Toplevel {
                title: d.window.title.clone(),
                width: d.window.width,
                height: d.window.height,
                min: (0, 0),
            },
            None => Toplevel {
                title: format!("{plugin}-{view}"),
                width: EDITOR_W,
                height: EDITOR_H,
                min: (0, 0),
            },
        };
        if self.settings.editor == EditorChoice::Builtin {
            let mut cfg = editor_host::Config::new(&view);
            cfg.state_dir = Some(self.paths.state.clone());
            if let Some(d) = &decl {
                cfg.keys = d.keys.clone();
                cfg.syntax = d.syntax;
                cfg.wrap = d.wrap;
            }
            spec.min = TOPLEVEL_MIN;
            let owner = Owner::Plugin {
                plugin: plugin.clone(),
                view: view.clone(),
            };
            match self.open_builtin(shell, &spec, cfg, owner, &text) {
                Ok(()) => {
                    if let Some(b) = &mut self.builtin {
                        // Status, title, list and the editor fields of the opening message.
                        let outs = b.host.plugin(&msg, self.clock.now_ms());
                        self.host_outs(shell, outs);
                    }
                    self.render_editor(shell);
                    return;
                }
                Err(e) => eprintln!("magic-palette: built-in editor: {e:#}; using $EDITOR"),
            }
            spec.min = (0, 0);
        }
        self.open_external(shell, plugin, view, spec, &text);
    }

    /// `$EDITOR` in a terminal (T3.3), for `editor = "external"`, `Ctrl+E` and when the
    /// built-in window cannot open.
    fn open_external(
        &mut self,
        shell: &mut dyn Shell,
        plugin: String,
        view: String,
        spec: Toplevel,
        text: &str,
    ) {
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
        match EditorWindow::open(&view, &spec, &file, text, &argv, self.waker.clone()) {
            Ok(win) => self.editor = Some(OpenEditor { plugin, view, win }),
            Err(e) => eprintln!("magic-palette: editor: {e:#}"),
        }
    }

    /// Close whatever editor is open (the built-in one sends `hidden` / saves first).
    fn close_editors(&mut self, shell: &mut dyn Shell) {
        if let Some(old) = self.editor.take() {
            old.win.close();
        }
        if let Some(b) = &mut self.builtin {
            let outs = b
                .host
                .shell(&ShellEvent::ToplevelClosed, self.clock.now_ms());
            self.host_outs(shell, outs);
        }
    }

    /// Open the built-in editor toplevel with `text`.
    fn open_builtin(
        &mut self,
        shell: &mut dyn Shell,
        spec: &Toplevel,
        mut cfg: editor_host::Config,
        owner: Owner,
        text: &str,
    ) -> Result<()> {
        let theme = &self.theme;
        let doc = match &mut self.edit_doc {
            Some(d) if d.theme() == theme => d,
            slot => slot.insert(EditDoc::new(theme, spec.width, spec.height, 1.0)?),
        };
        doc.resize(spec.width, spec.height, 1.0);
        let (cols, rows) = doc.text_area();
        let (x0, y0, cell_w, cell_h) = doc.cell_rect(0, 0);
        cfg.cols = cols;
        cfg.rows = rows;
        cfg.title = spec.title.clone();
        // The palette holds the keyboard while up: hide it first.
        self.hide(shell);
        shell.open_toplevel(spec)?;
        let mut host = editor_host::Host::new(cfg, text);
        host.set_metrics(Metrics {
            x0,
            y0,
            cell_w,
            cell_h,
        });
        self.builtin = Some(Builtin { owner, host });
        Ok(())
    }

    /// `magic palette edit <file>`: the built-in editor on a file, autosaved.
    /// `sent_at_ms` with `path` names the `--wait` clients of this request (a second `edit`
    /// of the same file must not answer them when it replaces this window).
    fn edit_file(
        &mut self,
        shell: &mut dyn Shell,
        path: &Path,
        title: Option<String>,
        sent_at_ms: u64,
    ) {
        let waiters = self
            .waits
            .lock()
            .unwrap()
            .remove(&(path.to_path_buf(), sent_at_ms))
            .unwrap_or_default();
        let text = match load_edit_file(path) {
            Ok(t) => t,
            Err(e) => {
                eprintln!("magic-palette: edit: {e}");
                answer(waiters, Reply::Err(e));
                return;
            }
        };
        self.close_editors(shell);
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let title = title.filter(|t| !t.is_empty()).unwrap_or(name);
        let spec = Toplevel {
            title: title.clone(),
            width: EDITOR_W,
            height: EDITOR_H,
            min: TOPLEVEL_MIN,
        };
        let mut cfg = editor_host::Config::new(&path.display().to_string());
        cfg.syntax = match path.extension().and_then(|e| e.to_str()) {
            Some("md" | "markdown") => palette_core::proto::Syntax::Markdown,
            _ => palette_core::proto::Syntax::Plain,
        };
        let owner = Owner::File {
            path: path.to_path_buf(),
            saved: text.replace("\r\n", "\n"),
            crlf: text.contains("\r\n"),
            waiters: Vec::new(),
            error: None,
            stamp: disk_stamp(path),
        };
        if let Err(e) = self.open_builtin(shell, &spec, cfg, owner, &text) {
            let e = format!("cannot open the editor window: {e:#}");
            eprintln!("magic-palette: edit: {e}");
            answer(waiters, Reply::Err(e));
            return;
        }
        if let Some(Builtin {
            owner: Owner::File { waiters: w, .. },
            ..
        }) = &mut self.builtin
        {
            *w = waiters;
        }
        self.render_editor(shell);
    }

    /// Carry out what the editor host asked for.
    fn host_outs(&mut self, shell: &mut dyn Shell, outs: Vec<HostOut>) {
        for o in outs {
            let Some(b) = &mut self.builtin else { return };
            match o {
                HostOut::Msg(m) => match &mut b.owner {
                    Owner::Plugin { plugin, .. } => {
                        #[cfg(test)]
                        self.sent.push((plugin.clone(), m.clone()));
                        if let Some(h) = &self.host {
                            h.send(plugin, m);
                        }
                    }
                    Owner::File {
                        path,
                        saved,
                        crlf,
                        error,
                        stamp,
                        ..
                    } => {
                        if let HostMsg::Editor {
                            text: Some(t),
                            event,
                            ..
                        } = &m
                            && *event != EditorEvent::Open
                            && t != saved
                        {
                            let res = if changed_on_disk(*stamp, disk_stamp(path)) {
                                Err(std::io::Error::other(CHANGED_MSG))
                            } else {
                                write_atomic(path, &line_ends(t, *crlf))
                            };
                            match res {
                                Ok(()) => {
                                    *stamp = disk_stamp(path);
                                    *saved = t.clone();
                                    if error.take().is_some() {
                                        b.host.plugin(&file_status(path, ""), 0);
                                    }
                                    if self.debug {
                                        eprintln!("magic-palette: saved {}", path.display());
                                    }
                                }
                                Err(e) => {
                                    let e = if e.to_string() == CHANGED_MSG {
                                        CHANGED_MSG.to_string()
                                    } else {
                                        format!("not saved: {e}")
                                    };
                                    eprintln!("magic-palette: {}: {e}", path.display());
                                    // Shown in the status line; `--wait` gets it as the error.
                                    b.host.plugin(&file_status(path, &e), 0);
                                    *error = Some(e);
                                }
                            }
                        }
                    }
                },
                HostOut::Effect(e) => {
                    let mode = match &b.owner {
                        Owner::Plugin { plugin, .. } => {
                            palette_core::host::child::plugin_effect_mode(plugin)
                        }
                        Owner::File { .. } => "editor".into(),
                    };
                    if let Err(err) = self.fx.run(&mode, &e) {
                        eprintln!("magic-palette: {}: {err}", e.name());
                    }
                }
                HostOut::Close => {
                    let b = self.builtin.take().expect("open");
                    shell.close_toplevel();
                    if let Owner::File {
                        path,
                        waiters,
                        error,
                        ..
                    } = b.owner
                    {
                        let reply = match error {
                            Some(e) => Reply::Err(format!("{}: {e}", path.display())),
                            None => Reply::Ok,
                        };
                        answer(waiters, reply);
                    }
                }
                HostOut::External(text) => {
                    let b = self.builtin.take().expect("open");
                    shell.close_toplevel();
                    match b.owner {
                        Owner::Plugin { plugin, view } => {
                            let decl = self.views.get(&format!("{plugin}.{view}"));
                            let spec = Toplevel {
                                title: decl.map_or_else(
                                    || format!("{plugin}-{view}"),
                                    |d| d.window.title.clone(),
                                ),
                                width: decl.map_or(EDITOR_W, |d| d.window.width),
                                height: decl.map_or(EDITOR_H, |d| d.window.height),
                                min: (0, 0),
                            };
                            self.open_external(shell, plugin, view, spec, &text);
                        }
                        Owner::File {
                            path,
                            saved,
                            crlf,
                            waiters,
                            stamp,
                            ..
                        } => {
                            // Save, then the file itself in `$EDITOR` (which may change it).
                            if text != saved
                                && let Err(e) = if changed_on_disk(stamp, disk_stamp(&path)) {
                                    Err(std::io::Error::other(CHANGED_MSG))
                                } else {
                                    write_atomic(&path, &line_ends(&text, crlf))
                                }
                            {
                                let e = format!("{}: not saved: {e}", path.display());
                                eprintln!("magic-palette: {e}");
                                answer(waiters, Reply::Err(e));
                                continue;
                            }
                            self.external_file(&path, waiters);
                        }
                    }
                }
            }
        }
    }

    /// `Ctrl+E` on a file: `$EDITOR <file>` in a terminal; `--wait` clients are answered when
    /// that process exits (a terminal that forks and returns at once answers early).
    fn external_file(&mut self, path: &Path, waiters: Vec<Sender<Reply>>) {
        let env = |k: &str| std::env::var(k).ok();
        let term = palette_core::fx::term::terminal_argv(
            self.settings.terminal.as_deref(),
            env("TERMINAL").as_deref(),
            &palette_core::fx::term::on_path,
        )
        .unwrap_or_default();
        let editor = editor_command(env("VISUAL").as_deref(), env("EDITOR").as_deref());
        let spec = Toplevel {
            title: "magic-edit".into(),
            width: EDITOR_W,
            height: EDITOR_H,
            min: (0, 0),
        };
        let argv = editor_argv(&term, &spec, &editor, path);
        let Some((cmd, args)) = argv.split_first() else {
            answer(waiters, Reply::Err("no terminal for $EDITOR".into()));
            return;
        };
        match std::process::Command::new(cmd).args(args).spawn() {
            Ok(mut child) => {
                std::thread::spawn(move || {
                    let reply = match child.wait() {
                        Ok(st) if st.success() => Reply::Ok,
                        Ok(st) => Reply::Err(format!("$EDITOR exited with {st}")),
                        Err(e) => Reply::Err(e.to_string()),
                    };
                    answer(waiters, reply);
                });
            }
            Err(e) => {
                eprintln!("magic-palette: {cmd}: {e}");
                answer(waiters, Reply::Err(format!("{cmd}: {e}")));
            }
        }
    }

    /// Patch the editor document from the host, retitle, place the IME rect, request a frame.
    fn render_editor(&mut self, shell: &mut dyn Shell) {
        let (Some(b), Some(doc)) = (&mut self.builtin, &mut self.edit_doc) else {
            return;
        };
        let frame = b.host.frame();
        let chrome = Chrome {
            status: b.host.status().unwrap_or_default().to_string(),
            read_only: b.host.read_only(),
            placeholder: b.host.placeholder().unwrap_or_default().to_string(),
            switcher: b.host.overlay().map(|o| Switcher {
                rows: o.items.iter().map(item_row).collect(),
                selected: Some(o.selected),
            }),
            title: b.host.title().to_string(),
            unsaved: b.host.unsaved(),
            line: b.host.position().0,
            col: b.host.position().1,
            words: b.host.word_count(),
            ..Chrome::default()
        };
        doc.apply(&frame, &chrome);
        if let Some((row, cell)) = frame
            .rows
            .iter()
            .enumerate()
            .find_map(|(i, r)| r.caret_cell.map(|c| (i, c)))
        {
            let cols = doc.text_area().0;
            let (x, y, w, h) = doc.cell_rect(row, cell.min(cols.saturating_sub(1)));
            shell.ime_rect(ImeRect {
                surface: Surface::Toplevel,
                x: x as i32,
                y: y as i32,
                w: w.max(1.0) as i32,
                h: h as i32,
            });
        }
        shell.redraw(Surface::Toplevel);
    }

    /// Debounced `changed` of the built-in editor.
    fn poll_editor(&mut self, shell: &mut dyn Shell) {
        let Some(b) = &mut self.builtin else { return };
        let outs = b.host.poll(self.clock.now_ms());
        if !outs.is_empty() {
            self.host_outs(shell, outs);
            self.render_editor(shell);
        }
    }

    fn arm_timer(&self) {
        let ed = self
            .builtin
            .as_ref()
            .and_then(|b| b.host.deadline())
            .map(|ms| self.clock.instant(ms));
        // The loading skeleton's 150 ms delay, only while the palette is open (hidden: no wake).
        let doc = self
            .doc
            .deadline(Instant::now())
            .filter(|_| self.engine.is_open());
        let at = [self.engine.next_deadline(), ed, doc]
            .into_iter()
            .flatten()
            .min();
        self.timer.arm(at);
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
                let plugin = a.mode.split('.').next().unwrap_or(&a.mode).to_string();
                let (now, later): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending_opens)
                    .into_iter()
                    .partition(|(p, _)| *p == plugin);
                self.pending_opens = later;
                self.ready.insert(plugin);
                for (p, v) in now {
                    self.open_view(&format!("{p}.{v}"));
                }
                let links = self.links();
                self.engine.set_links(&links);
                continue;
            }
            // The host's crash/stop notice: `editor` sends are dropped until the next `ready`.
            if let PluginMsg::Error { message, .. } = &a.msg {
                let plugin = a.mode.split('.').next().unwrap_or(&a.mode);
                if message.starts_with(&format!("plugin {plugin} ")) {
                    self.ready.remove(plugin);
                }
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
                if !self.line_key(k) {
                    self.engine.key(k);
                }
            }
            ShellEvent::Text(t) => {
                self.set_preedit(shell, "");
                self.engine.insert(&t);
            }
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
            ShellEvent::ToplevelClosed => {
                if let Some(b) = &mut self.builtin {
                    let outs = b
                        .host
                        .shell(&ShellEvent::ToplevelClosed, self.clock.now_ms());
                    self.host_outs(shell, outs);
                }
            }
            // REF: mousedown on a row chooses it (no hover selection). The actions panel takes
            // the click while open; a link in the preview / detail pane opens.
            ShellEvent::Pointer {
                x,
                y,
                pressed: Some(true),
            } => {
                if self.model.panel.is_some() {
                    if let Some(i) = self.doc.action_at(x, y) {
                        self.engine.panel_click(i);
                    }
                } else if let Some(url) = self.doc.link_at(x, y) {
                    let effect = Effect::OpenUrl { url };
                    if let Err(e) = self.fx.run("search", &effect) {
                        eprintln!("magic-palette: open link: {e}");
                    }
                    self.hide(shell);
                } else if let Some(r) = self.doc.row_at(x, y) {
                    self.engine.click(r);
                }
            }
            // Motion: hover fill only, never the selection (plan palette-7 U16).
            ShellEvent::Pointer {
                x,
                y,
                pressed: None,
            } => {
                if self.doc.hover(x, y) && shell.visible() {
                    shell.redraw(Surface::Palette);
                }
            }
            ShellEvent::Pointer { .. } => {}
            ShellEvent::Preedit { text, .. } => self.set_preedit(shell, &text),
        }
        self.poll_editor(shell);
        self.editor_events(shell);
        self.answers();
        self.engine.poll();
        self.outputs(shell);
        if self.engine.is_open() {
            self.render(shell, false);
        } else if shell.visible() {
            shell.hide();
        }
        self.arm_timer();
        Flow::Continue
    }

    fn document(&mut self, surface: Surface) -> Option<&mut blitz_dom::BaseDocument> {
        let d: &mut blitz_dom::BaseDocument = match surface {
            Surface::Palette => self.doc.document(),
            Surface::Toplevel => {
                self.builtin.as_ref()?;
                self.edit_doc.as_mut()?.document()
            }
        };
        Some(d)
    }

    fn toplevel_event(&mut self, shell: &mut dyn Shell, ev: ShellEvent) -> Flow {
        let now = self.clock.now_ms();
        let (Some(b), Some(doc)) = (&mut self.builtin, &mut self.edit_doc) else {
            return Flow::Continue;
        };
        let outs = match &ev {
            ShellEvent::Resized {
                width,
                height,
                scale,
            } => {
                doc.resize(*width, *height, *scale as f32);
                let (cols, rows) = doc.text_area();
                let (x0, y0, cell_w, cell_h) = doc.cell_rect(0, 0);
                b.host.set_metrics(Metrics {
                    x0,
                    y0,
                    cell_w,
                    cell_h,
                });
                b.host.resize(cols, rows, now)
            }
            ShellEvent::Wake => vec![],
            _ => b.host.shell(&ev, now),
        };
        self.host_outs(shell, outs);
        self.render_editor(shell);
        self.answers();
        self.engine.poll();
        self.outputs(shell);
        self.arm_timer();
        Flow::Continue
    }
}

/// `hello.caps`: `editor_builtin` only when the built-in editor is the setting.
/// Copy the settings `reload` applies live from `new` into `cur`; `true` = something changed.
fn take_live(cur: &mut Settings, new: Settings) -> bool {
    let changed = cur.engines != new.engines
        || cur.assistants != new.assistants
        || cur.tools != new.tools
        || cur.alias != new.alias
        || cur.prefix != new.prefix
        || cur.fallback != new.fallback;
    if changed {
        cur.engines = new.engines;
        cur.assistants = new.assistants;
        cur.tools = new.tools;
        cur.alias = new.alias;
        cur.prefix = new.prefix;
        cur.fallback = new.fallback;
    }
    changed
}

/// `magic-palette: trace input=">s arrow" rows=12 first="→  Right arrow" panel=-|"<filter>"`.
fn trace_line(m: &UiModel) -> String {
    let first = m
        .rows
        .iter()
        .find(|r| !r.note)
        .map_or("", |r| r.title.as_str());
    let panel = m
        .panel
        .as_ref()
        .map_or("-".to_string(), |p| format!("{:?}", p.filter));
    format!(
        "magic-palette: trace input={:?} rows={} first={first:?} panel={panel}",
        m.input.text,
        m.rows.len()
    )
}

fn host_caps(settings: &Settings) -> Vec<String> {
    // Optional caps the host can use now: `confirm` (engine y/N step, lane A).
    palette_core::proto::CAPS
        .iter()
        .chain(&[
            palette_core::proto::CAP_CONFIRM,
            palette_core::proto::CAP_PREVIEW,
        ])
        .filter(|c| {
            settings.editor == EditorChoice::Builtin
                || **c != palette_core::proto::CAP_EDITOR_BUILTIN
        })
        .map(|c| c.to_string())
        .chain(
            palette_core::fx::type_text::detect()
                .any()
                .then(|| palette_core::proto::CAP_TYPE_TEXT.to_string()),
        )
        .collect()
}

/// A plugin `list` item as a switcher row.
fn item_row(i: &palette_core::proto::Item) -> palette_core::model::Row {
    palette_core::model::Row {
        title: i.title.clone(),
        subtitle: i.subtitle.clone(),
        icon: i.icon.clone(),
        badge: i.badge.clone(),
        ..Default::default()
    }
}

/// Keys as text for tests: `"enter"` → `ShellEvent::Key`.
pub fn key(s: &str) -> ShellEvent {
    ShellEvent::Key(s.parse().expect("key"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn changed_on_disk_decision() {
        let t = std::time::SystemTime::UNIX_EPOCH;
        assert!(!changed_on_disk(None, None));
        assert!(!changed_on_disk(Some((t, 1)), Some((t, 1))));
        assert!(!changed_on_disk(Some((t, 1)), None));
        assert!(changed_on_disk(Some((t, 1)), Some((t, 2))));
        assert!(changed_on_disk(None, Some((t, 0))));
    }

    #[test]
    fn write_atomic_keeps_private_mode() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("s");
        std::fs::write(&f, "a").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
        write_atomic(&f, "bb").unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "bb");
        assert_eq!(
            std::fs::metadata(&f).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let n = d.path().join("new");
        write_atomic(&n, "x").unwrap();
        assert_eq!(
            std::fs::metadata(&n).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn autosave_refuses_outside_change() {
        let mut t = app(EditorChoice::Builtin);
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("n.txt");
        std::fs::write(&f, "one").unwrap();
        t.a.edit_file(&mut t.sh, &f, None, 1);
        std::fs::write(&f, "outside change").unwrap();
        t.top(ShellEvent::Text("x".into()));
        t.top(key("esc"));
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "outside change");
    }

    use super::*;
    use crate::shell::NullShell;
    use palette_core::paths::Env;
    use palette_core::proto::{Cursor, EditorExt, Item};

    fn paths(tmp: &tempfile::TempDir) -> Paths {
        let p = |s: &str| Some(tmp.path().join(s).to_string_lossy().into_owned());
        Paths::from(&Env {
            home: p("home"),
            config: p("config"),
            data: p("data"),
            state: p("state"),
            cache: p("cache"),
            runtime: p("run"),
            uid: 0,
        })
    }

    struct T {
        a: App,
        sh: NullShell,
        clock: Arc<AtomicU64>,
        fx: RecordFx,
        _tmp: tempfile::TempDir,
    }

    fn app(editor: EditorChoice) -> T {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths(&tmp);
        let mut settings = Settings::new();
        settings.editor = editor;
        let fx = RecordFx::default();
        let sh = NullShell::default();
        let cfg = AppConfig {
            paths: p,
            settings,
            fx: Box::new(fx.clone()),
            plugins: false,
            exe: None,
            debug: false,
        };
        let mut a = App::new(cfg, sh.waker(), Queue::default()).unwrap();
        let clock = a.fake_clock();
        T {
            a,
            sh,
            clock,
            fx,
            _tmp: tmp,
        }
    }

    fn msg(text: Option<&str>, ext: EditorExt) -> PluginMsg {
        PluginMsg::Editor {
            view: "braindump".into(),
            text: text.map(Into::into),
            status: Some("saved here".into()),
            title: None,
            list: None,
            ext,
        }
    }

    impl T {
        fn open(&mut self, text: &str) {
            let m = msg(Some(text), EditorExt::default());
            self.a.editor_msg(&mut self.sh, "kh.braindump", m);
        }
        fn push(&mut self, m: PluginMsg) {
            self.a.editor_msg(&mut self.sh, "kh.braindump", m);
        }
        fn top(&mut self, ev: ShellEvent) {
            self.a.toplevel_event(&mut self.sh, ev);
        }
        fn at(&mut self, ms: u64) {
            self.clock.store(ms, Ordering::SeqCst);
            self.a.event(&mut self.sh, ShellEvent::Wake);
        }
        /// `(event, text)` of the editor messages sent so far, then cleared.
        fn sent(&mut self) -> Vec<(EditorEvent, String)> {
            self.a
                .sent
                .drain(..)
                .filter_map(|(_, m)| match m {
                    HostMsg::Editor { event, text, .. } => Some((event, text.unwrap_or_default())),
                    _ => None,
                })
                .collect()
        }
        fn row0(&mut self) -> String {
            self.a.editor_snapshot().expect("open").rows[0].text()
        }
    }

    fn ev(e: EditorEvent, t: &str) -> (EditorEvent, String) {
        (e, t.to_string())
    }

    #[test]
    fn app_click_on_a_row_chooses_it() {
        let mut t = app(EditorChoice::Builtin);
        t.a.enqueue(Cmd::Show);
        t.a.event(&mut t.sh, ShellEvent::Wake);
        t.a.event(&mut t.sh, ShellEvent::Text(">s ".into()));
        for _ in 0..400 {
            t.a.event(&mut t.sh, ShellEvent::Wake);
            if t.a.model().rows.len() > 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let rows = t.a.model().rows.clone();
        assert!(rows.len() > 2, "{rows:?}");
        // the input bar: nothing
        t.a.event(
            &mut t.sh,
            ShellEvent::Pointer {
                x: 360.0,
                y: 2.0,
                pressed: Some(true),
            },
        );
        assert!(t.fx.0.lock().unwrap().is_empty());
        // a row: hit-test the drawn list and choose (REF: mousedown runs it)
        let y = (0..460)
            .map(|y| y as f32)
            .find(|y| t.a.doc.row_at(360.0, *y) == Some(1))
            .expect("row 1 drawn");
        t.a.event(
            &mut t.sh,
            ShellEvent::Pointer {
                x: 360.0,
                y: y + 4.0,
                pressed: Some(true),
            },
        );
        assert_eq!(t.fx.0.lock().unwrap().len(), 1, "one effect");
    }

    #[test]
    fn panel_click_runs_action() {
        let mut t = app(EditorChoice::Builtin);
        t.a.enqueue(Cmd::Show);
        t.a.event(&mut t.sh, ShellEvent::Wake);
        t.a.event(&mut t.sh, ShellEvent::Text(">s ".into()));
        for _ in 0..400 {
            t.a.event(&mut t.sh, ShellEvent::Wake);
            if t.a.model().rows.len() > 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        t.a.event(&mut t.sh, key("ctrl+k"));
        let p = t.a.model().panel.clone().expect("panel open");
        // hover over a panel row: fill only, the panel selection stays
        let y = (0..460)
            .map(|y| y as f32)
            .find(|y| t.a.doc.action_at(600.0, *y) == Some(0))
            .expect("panel row 0 drawn");
        t.a.event(
            &mut t.sh,
            ShellEvent::Pointer {
                x: 600.0,
                y: y + 4.0,
                pressed: None,
            },
        );
        assert_eq!(t.a.model().panel.as_ref().unwrap().selected, p.selected);
        assert!(t.fx.0.lock().unwrap().is_empty());
        // click: the row runs (symbols: the item's own action or a host Copy), panel closes
        t.a.event(
            &mut t.sh,
            ShellEvent::Pointer {
                x: 600.0,
                y: y + 4.0,
                pressed: Some(true),
            },
        );
        assert_eq!(p.rows[0].id, "host.copy", "{:?}", p.rows);
        assert_eq!(t.fx.0.lock().unwrap().len(), 1, "Copy ran");
        assert!(!t.a.engine.is_open(), "copy hides the palette");
    }

    #[test]
    fn app_editor_builtin_open_type_debounce_save_close() {
        let mut t = app(EditorChoice::Builtin);
        t.open("hi");
        let top = t.sh.toplevel().cloned().expect("toplevel");
        assert_eq!(top.min, TOPLEVEL_MIN, "built-in toplevel");
        assert_eq!(top.title, "kh-braindump");
        assert_eq!(t.sh.frames.last(), Some(&Surface::Toplevel));
        let snap = t.a.editor_snapshot().unwrap();
        assert_eq!(
            (snap.rows[0].text().as_str(), snap.status.as_str()),
            ("hi", "saved here")
        );
        assert!(t.a.document(Surface::Toplevel).is_some());
        // Ctrl+End then type: the plugin hears nothing before the debounce.
        t.top(key("ctrl+end"));
        t.top(ShellEvent::Text("!".into()));
        assert_eq!(t.row0(), "hi!");
        assert!(t.sent().is_empty());
        t.at(399);
        assert!(t.sent().is_empty());
        t.at(400);
        assert_eq!(t.sent(), vec![ev(EditorEvent::Changed, "hi!")]);
        t.top(key("ctrl+s"));
        assert_eq!(t.sent(), vec![ev(EditorEvent::Save, "hi!")]);
        // Esc: `hidden` with the final text, window gone.
        t.top(ShellEvent::Text("?".into()));
        t.top(key("esc"));
        assert_eq!(t.sent(), vec![ev(EditorEvent::Hidden, "hi!?")]);
        assert!(t.sh.toplevel().is_none());
        assert!(t.a.editor_snapshot().is_none());
        assert!(t.a.document(Surface::Toplevel).is_none());
        // Typing after close goes nowhere.
        t.top(ShellEvent::Text("x".into()));
        t.at(2000);
        assert!(t.sent().is_empty());
    }

    #[test]
    fn take_live_copies_only_link_and_lane_a_settings() {
        let mut cur = Settings::parse("theme = \"dark\"\n").unwrap();
        let new = Settings::parse(
            "theme = \"light\"\n[alias]\nff = \"https://x.example/?q={query}\"\n\
             [[tool]]\nname = \"Logs\"\nprefix = \"zl\"\nurl = \"https://l.example/?q={query}\"\n",
        )
        .unwrap();
        assert!(take_live(&mut cur, new.clone()));
        assert_eq!(cur.alias.len(), 1);
        assert_eq!(cur.tools.len(), 1);
        assert_ne!(cur.theme, new.theme, "the theme has its own reload");
        assert!(!take_live(&mut cur, new), "unchanged = no re-apply");
    }

    #[test]
    fn app_trace_line() {
        let mut m = UiModel::default();
        m.input.text = ">s arrow".into();
        m.rows = vec![palette_core::model::Row {
            title: "→  Right arrow".into(),
            ..Default::default()
        }];
        assert_eq!(
            trace_line(&m),
            r#"magic-palette: trace input=">s arrow" rows=1 first="→  Right arrow" panel=-"#
        );
        m.panel = Some(palette_core::engine::panel::PanelView {
            title: "a".into(),
            rows: Vec::new(),
            selected: 0,
            filter: "cop".into(),
        });
        assert!(trace_line(&m).ends_with(r#"panel="cop""#));
    }

    #[test]
    fn app_editor_external_setting_and_caps() {
        let mut t = app(EditorChoice::External);
        t.open("hi");
        assert!(t.a.builtin.is_none());
        let top = t.sh.toplevel().cloned();
        assert!(top.as_ref().is_none_or(|s| s.min == (0, 0)), "{top:?}");
        let mut s = Settings::new();
        assert!(host_caps(&s).iter().any(|c| c == "editor_builtin"));
        s.editor = EditorChoice::External;
        let caps: Vec<String> = host_caps(&s)
            .into_iter()
            .filter(|c| c != "type_text")
            .collect();
        assert!(!caps.iter().any(|c| c == "editor_builtin"));
        // - editor_builtin + confirm + preview
        assert_eq!(caps.len(), palette_core::proto::CAPS.len() + 1);
        assert!(caps.iter().any(|c| c == "confirm"));
        assert!(caps.iter().any(|c| c == "preview"));
    }

    #[test]
    fn app_editor_ctrl_e_hands_over_to_external() {
        let mut t = app(EditorChoice::Builtin);
        t.open("draft");
        t.top(key("ctrl+e"));
        assert!(t.a.builtin.is_none());
        assert!(t.sh.toplevel().is_none_or(|s| s.min == (0, 0)));
    }

    #[test]
    fn app_editor_pointer_scroll_preedit_and_ime_rect() {
        let mut t = app(EditorChoice::Builtin);
        let text: String = (0..200).map(|i| format!("line {i}\n")).collect();
        t.open(&text);
        t.top(ShellEvent::Resized {
            width: 760,
            height: 520,
            scale: 2.0,
        });
        assert_eq!(t.row0(), "line 0");
        t.top(ShellEvent::Scroll(3.0));
        assert_eq!(t.row0(), "line 3");
        // Click on the second visible row, type: lands on line 4.
        let (x, y, ..) = t.a.edit_doc.as_mut().unwrap().cell_rect(1, 0);
        for p in [Some(true), Some(false)] {
            t.top(ShellEvent::Pointer {
                x: x + 1.0,
                y: y + 1.0,
                pressed: p,
            });
        }
        t.top(ShellEvent::Text(">".into()));
        assert!(t.a.editor_text().unwrap().contains("\n>line 4\n"));
        t.top(ShellEvent::Preedit {
            text: "ka".into(),
            cursor: Some((2, 2)),
        });
        let snap = t.a.editor_snapshot().unwrap();
        assert!(snap.rows[1].text().starts_with(">ka"), "{:?}", snap.rows[1]);
        let r = *t.sh.ime_rects.last().unwrap();
        assert_eq!((r.surface, r.y), (Surface::Toplevel, y as i32));
        assert!(r.x > x as i32, "{r:?}");
        // Preedit is not text.
        assert!(!t.a.editor_text().unwrap().contains("ka"));
        // A small window shows fewer rows.
        t.top(ShellEvent::Resized {
            width: 320,
            height: 200,
            scale: 1.0,
        });
        assert!(t.a.editor_snapshot().unwrap().rows.len() < 10);
    }

    #[test]
    fn app_editor_plugin_pushes_text_list_and_close() {
        let mut t = app(EditorChoice::Builtin);
        t.open("a");
        let rev0 = t.a.builtin.as_ref().unwrap().host.rev();
        // A push at the current rev applies.
        let ext = EditorExt {
            base_rev: Some(rev0),
            cursor: Some(Cursor { line: 0, col: 1 }),
            ..Default::default()
        };
        t.push(msg(Some("b"), ext.clone()));
        assert_eq!(t.row0(), "b");
        // The user types; a stale push is dropped with a status.
        t.top(ShellEvent::Text("x".into()));
        t.push(msg(Some("stale"), ext));
        let snap = t.a.editor_snapshot().unwrap();
        assert_eq!(
            (snap.rows[0].text().as_str(), snap.status.as_str()),
            ("bx", "kept yours")
        );
        // Switcher list → overlay → Enter = pick.
        let item = |id: &str, title: &str| Item {
            id: id.into(),
            title: title.into(),
            ..Default::default()
        };
        t.push(PluginMsg::Editor {
            view: "braindump".into(),
            text: None,
            status: None,
            title: Some("Second".into()),
            list: Some(vec![item("1", "One"), item("2", "Two")]),
            ext: EditorExt::default(),
        });
        // The manifest title stays (float rules match it), whatever the plugin calls the text.
        assert_eq!(t.sh.toplevel().unwrap().title, "kh-braindump");
        let sw = t.a.editor_snapshot().unwrap().switcher.unwrap();
        assert_eq!(sw.titles, vec!["One", "Two"]);
        t.top(key("down"));
        t.top(key("enter"));
        let picks: Vec<_> =
            t.a.sent
                .drain(..)
                .filter_map(|(_, m)| match m {
                    HostMsg::Editor {
                        event: EditorEvent::Pick,
                        item,
                        ..
                    } => item,
                    _ => None,
                })
                .collect();
        assert_eq!(picks, vec!["2".to_string()]);
        // Copy (Ctrl+A, Ctrl+C) runs the clipboard effect.
        t.top(key("ctrl+a"));
        t.top(key("ctrl+c"));
        let fx = t.fx.0.lock().unwrap().clone();
        assert!(
            fx.iter()
                .any(|(_, e)| matches!(e, Effect::Copy { text, .. } if text == "bx")),
            "{fx:?}"
        );
        // Plugin `close`: hidden + window gone.
        t.push(msg(
            None,
            EditorExt {
                close: true,
                ..Default::default()
            },
        ));
        assert!(t.sh.toplevel().is_none());
        assert_eq!(t.sent().last().map(|e| e.0), Some(EditorEvent::Hidden));
    }

    #[test]
    fn app_editor_compositor_close_sends_hidden() {
        let mut t = app(EditorChoice::Builtin);
        t.open("z");
        t.a.event(&mut t.sh, ShellEvent::ToplevelClosed);
        assert_eq!(t.sent(), vec![ev(EditorEvent::Hidden, "z")]);
        assert!(t.sh.toplevel().is_none());
    }

    #[test]
    fn edit_file_autosave_wait_and_refusals() {
        let mut t = app(EditorChoice::Builtin);
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("notes.md");
        std::fs::write(&f, "one\r\ntwo\r\n").unwrap();
        let (tx, rx) = channel();
        t.a.waits.lock().unwrap().insert((f.clone(), 7), vec![tx]);
        t.a.edit_file(&mut t.sh, &f, None, 7);
        assert_eq!(t.sh.toplevel().unwrap().title, "notes.md");
        assert_eq!(t.row0(), "one");
        t.top(key("ctrl+end"));
        t.top(ShellEvent::Text("three".into()));
        t.at(399);
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "one\r\ntwo\r\n");
        t.at(400);
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "one\r\ntwo\r\nthree");
        assert!(rx.try_recv().is_err(), "--wait still blocked");
        t.top(ShellEvent::Text("!".into()));
        t.top(key("esc"));
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "one\r\ntwo\r\nthree!");
        assert_eq!(rx.try_recv(), Ok(Reply::Ok));
        assert!(t.sh.toplevel().is_none());
        // Missing file: empty, created on save; title from the request.
        let g = dir.path().join("new.txt");
        t.a.edit_file(&mut t.sh, &g, Some("Commit message".into()), 0);
        assert_eq!(t.sh.toplevel().unwrap().title, "Commit message");
        assert!(!g.exists());
        t.top(ShellEvent::Text("x".into()));
        t.top(key("esc"));
        assert_eq!(std::fs::read_to_string(&g).unwrap(), "x");
        // Refusals answer the waiter with the reason and open nothing.
        let big = dir.path().join("big");
        std::fs::write(&big, vec![b'a'; EDIT_MAX + 1]).unwrap();
        let bin = dir.path().join("bin");
        std::fs::write(&bin, [0xff, 0xfe, 0x00]).unwrap();
        for (p, want) in [(&big, "too large"), (&bin, "not UTF-8")] {
            let (tx, rx) = channel();
            t.a.waits.lock().unwrap().insert((p.clone(), 1), vec![tx]);
            t.a.edit_file(&mut t.sh, p, None, 1);
            assert!(t.sh.toplevel().is_none());
            match rx.try_recv() {
                Ok(Reply::Err(e)) => assert!(e.contains(want), "{e}"),
                other => panic!("{other:?}"),
            }
        }
        assert!(load_edit_file(dir.path()).is_err(), "a directory");
    }

    #[test]
    fn edit_file_replaces_plugin_editor() {
        let mut t = app(EditorChoice::Builtin);
        t.open("kept");
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("a.txt");
        t.a.enqueue(Cmd::Edit {
            path: f.display().to_string(),
            title: None,
            wait: false,
        });
        t.at(0);
        assert_eq!(t.sent(), vec![ev(EditorEvent::Hidden, "kept")]);
        assert_eq!(t.sh.toplevel().unwrap().title, "a.txt");
    }

    /// Review findings: a second `edit --wait` of an open file keeps waiting; a failed save
    /// is shown and reported; shutdown saves and answers; a symlink stays a symlink.
    #[test]
    fn edit_file_reopen_save_error_shutdown_symlink() {
        let mut t = app(EditorChoice::Builtin);
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("COMMIT_EDITMSG");
        let wait = |t: &mut T, key: u64| {
            let (tx, rx) = channel();
            t.a.waits.lock().unwrap().insert((f.clone(), key), vec![tx]);
            rx
        };
        let first = wait(&mut t, 1);
        t.a.edit_file(&mut t.sh, &f, None, 1);
        let second = wait(&mut t, 2);
        t.a.edit_file(&mut t.sh, &f, None, 2);
        assert_eq!(first.try_recv(), Ok(Reply::Ok), "replaced window answered");
        assert!(
            second.try_recv().is_err(),
            "the new window's client keeps waiting"
        );
        t.top(ShellEvent::Text("msg".into()));
        t.top(key("esc"));
        assert_eq!(second.try_recv(), Ok(Reply::Ok));
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "msg");

        // Save into a directory that is gone: status line + error for --wait.
        let sub = dir.path().join("sub");
        std::fs::create_dir(&sub).unwrap();
        let g = sub.join("x.txt");
        let (tx, rx) = channel();
        t.a.waits.lock().unwrap().insert((g.clone(), 3), vec![tx]);
        t.a.edit_file(&mut t.sh, &g, None, 3);
        std::fs::remove_dir(&sub).unwrap();
        t.top(ShellEvent::Text("y".into()));
        t.at(1000);
        let status = t.a.editor_snapshot().unwrap().status;
        assert!(status.starts_with("not saved"), "{status}");
        t.top(key("esc"));
        match rx.try_recv() {
            Ok(Reply::Err(e)) => assert!(e.contains("not saved"), "{e}"),
            other => panic!("{other:?}"),
        }

        // Shutdown with an open file editor: the last keys are saved, --wait answered.
        let real = dir.path().join("real.txt");
        std::fs::write(&real, "a").unwrap();
        let link = dir.path().join("link.txt");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let (tx, rx) = channel();
        t.a.waits
            .lock()
            .unwrap()
            .insert((link.clone(), 4), vec![tx]);
        t.a.edit_file(&mut t.sh, &link, None, 4);
        t.top(key("ctrl+end"));
        t.top(ShellEvent::Text("b".into()));
        t.a.shutdown();
        assert_eq!(rx.try_recv(), Ok(Reply::Ok));
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "ab");
        assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
        let stray: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".magic-edit"))
            .collect();
        assert!(stray.is_empty(), "{stray:?}");
    }
}
