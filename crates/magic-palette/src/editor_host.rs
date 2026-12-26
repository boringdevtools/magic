//! Built-in editor host (palette-editor-plan 2.2): owns a `palette_edit::Editor`, routes keys
//! (plugin-declared → `editor.key`, else the editor table), debounces `changed` (400 ms,
//! injected clock), tracks `rev`/`base_rev`, writes the recovery file. Pure: no shell.
//! Owner: E4.1 (S4).
//!
//! Time is `now_ms` (any monotonic millisecond clock). The host never reads a clock; the app
//! calls [`Host::poll`] at [`Host::deadline`]. Output is a list of [`Out`] for the app to carry
//! out; the drawable state is read through [`Host::frame`], [`Host::status`] and friends.

use std::collections::BTreeSet;
use std::path::PathBuf;

use palette_core::model::PaletteKey;
use palette_core::proto::{
    Cursor, EditorEvent, EditorExt, Effect, HostEditorExt, HostMsg, Item, PluginMsg, Syntax,
};
use palette_edit::{Cmd, Editor, FindCmd, Frame, Options, Outcome};

use crate::shell::ShellEvent;

/// `editor.changed` debounce (protocol section 3).
pub const DEBOUNCE_MS: u64 = 400;
/// Presses on the same cell within this many ms count as a double/triple click.
pub const CLICK_MS: u64 = 400;
/// Status shown when a plugin text was not applied.
pub const KEPT_YOURS: &str = "kept yours";
/// Status shown when text would pass the editor limit.
pub const TOO_LARGE: &str = "too large (limit 512 KiB)";

/// The editing core the host drives (implemented by [`Editor`]; tests use a fake).
pub trait Core {
    fn command(&mut self, cmd: Cmd, now_ms: u64) -> Outcome;
    fn set_text(&mut self, text: &str);
    fn text(&self) -> String;
    fn rev(&self) -> u64;
    fn cursor_chars(&self) -> (usize, usize);
    fn set_cursor_chars(&mut self, line: usize, col: usize);
    fn set_syntax(&mut self, syntax: palette_edit::Syntax);
    fn set_read_only(&mut self, read_only: bool);
    fn options(&self) -> Options;
    fn set_options(&mut self, opts: Options);
    fn set_max_text(&mut self, _bytes: usize) {}
    fn frame(&mut self) -> Frame;
}

impl Core for Editor {
    fn command(&mut self, cmd: Cmd, now_ms: u64) -> Outcome {
        Editor::command(self, cmd, now_ms)
    }
    fn set_text(&mut self, text: &str) {
        Editor::set_text(self, text)
    }
    fn text(&self) -> String {
        Editor::text(self)
    }
    fn rev(&self) -> u64 {
        Editor::rev(self)
    }
    fn cursor_chars(&self) -> (usize, usize) {
        Editor::cursor_chars(self)
    }
    fn set_cursor_chars(&mut self, line: usize, col: usize) {
        Editor::set_cursor_chars(self, line, col)
    }
    fn set_syntax(&mut self, syntax: palette_edit::Syntax) {
        Editor::set_syntax(self, syntax)
    }
    fn set_read_only(&mut self, read_only: bool) {
        Editor::set_read_only(self, read_only)
    }
    fn options(&self) -> Options {
        Editor::options(self)
    }
    fn set_options(&mut self, opts: Options) {
        Editor::set_options(self, opts)
    }
    fn set_max_text(&mut self, bytes: usize) {
        Editor::set_max_text(self, bytes)
    }
    fn frame(&mut self) -> Frame {
        Editor::frame(self)
    }
}

/// Pixel geometry of the text area, to turn pointer positions and sizes into cells.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Metrics {
    /// Top-left of the text area in logical px.
    pub x0: f32,
    pub y0: f32,
    pub cell_w: f32,
    pub cell_h: f32,
}

#[derive(Debug, Clone)]
pub struct Config {
    /// `<plugin>.<view>`.
    pub view: String,
    pub title: String,
    /// `<state>/editor/<view>.md` is the recovery file; `None` = no recovery file.
    pub state_dir: Option<PathBuf>,
    /// Manifest keys, declared to the plugin (`ctrl+shift+s`, …).
    pub keys: Vec<String>,
    pub syntax: Syntax,
    pub wrap: bool,
    pub cols: usize,
    pub rows: usize,
    /// Longest text in bytes ([`palette_edit::MAX_TEXT`]; only a file of its own may be longer).
    pub max_text: usize,
}

impl Config {
    pub fn new(view: &str) -> Config {
        Config {
            view: view.into(),
            title: String::new(),
            state_dir: None,
            keys: Vec::new(),
            syntax: Syntax::Plain,
            wrap: true,
            cols: 80,
            rows: 24,
            max_text: palette_edit::MAX_TEXT,
        }
    }
}

/// What the app has to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Out {
    /// Send to the plugin (always a `HostMsg::Editor`).
    Msg(HostMsg),
    /// Host effect (`Copy` for copy/cut).
    Effect(Effect),
    /// Close the window (a `hidden` message precedes this in the list).
    Close,
    /// Hand the text to `$EDITOR` in a terminal (the external path).
    External(String),
}

/// The switcher overlay (plugin `list`).
#[derive(Debug, Clone, PartialEq)]
pub struct Overlay {
    pub items: Vec<Item>,
    pub selected: usize,
}

pub struct Host<E: Core = Editor> {
    cfg: Config,
    ed: E,
    keys: BTreeSet<String>,
    title: String,
    status: Option<String>,
    host_status: Option<String>,
    placeholder: Option<String>,
    overlay: Option<Overlay>,
    find_open: bool,
    find_query: String,
    /// Debounced `changed` due at this time.
    due: Option<u64>,
    /// Buffer revision last sent to the plugin (any event carrying text).
    sent_rev: u64,
    /// The recovery file is on disk.
    recovery: bool,
    metrics: Option<Metrics>,
    button_down: bool,
    /// Last press: time, cell, click count (double/triple click detection).
    last_click: Option<(u64, (usize, usize), u8)>,
    closed: bool,
    /// `(rev, words)` of the last [`Host::word_count`].
    words: std::cell::Cell<Option<(u64, usize)>>,
}

impl Host<Editor> {
    pub fn new(cfg: Config, text: &str) -> Host<Editor> {
        let opts = Options {
            syntax: edit_syntax(cfg.syntax),
            wrap: cfg.wrap,
            cols: cfg.cols,
            rows: cfg.rows,
            read_only: false,
        };
        Host::with_core(cfg, Editor::new(text, opts))
    }
}

impl<E: Core> Host<E> {
    pub fn with_core(cfg: Config, mut ed: E) -> Host<E> {
        ed.set_max_text(cfg.max_text);
        let keys = cfg.keys.iter().map(|k| norm_key(k)).collect();
        let title = cfg.title.clone();
        let sent_rev = ed.rev();
        Host {
            cfg,
            ed,
            keys,
            title,
            status: None,
            host_status: None,
            placeholder: None,
            overlay: None,
            find_open: false,
            find_query: String::new(),
            due: None,
            sent_rev,
            recovery: false,
            metrics: None,
            button_down: false,
            last_click: None,
            closed: false,
            words: std::cell::Cell::new(None),
        }
    }

    // ---- state the UI draws ----

    pub fn frame(&mut self) -> Frame {
        self.ed.frame()
    }

    /// Host status wins (`kept yours`, too large) until the next edit; else the plugin's.
    pub fn status(&self) -> Option<&str> {
        self.host_status.as_deref().or(self.status.as_deref())
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    /// Shown while the buffer is empty.
    pub fn placeholder(&self) -> Option<&str> {
        self.placeholder.as_deref()
    }

    pub fn read_only(&self) -> bool {
        self.ed.options().read_only
    }

    pub fn overlay(&self) -> Option<&Overlay> {
        self.overlay.as_ref()
    }

    /// Edited since the text last went to the plugin (`●` in the footer).
    pub fn unsaved(&self) -> bool {
        self.ed.rev() != self.sent_rev
    }

    /// Caret as 1-based `(line, column in chars)`.
    pub fn position(&self) -> (usize, usize) {
        let (l, c) = self.ed.cursor_chars();
        (l + 1, c + 1)
    }

    /// Whitespace-separated words of the text (cached per revision).
    pub fn word_count(&self) -> usize {
        let rev = self.ed.rev();
        match self.words.get() {
            Some((r, n)) if r == rev => n,
            _ => {
                let n = self.ed.text().split_whitespace().count();
                self.words.set(Some((rev, n)));
                n
            }
        }
    }

    pub fn find_open(&self) -> bool {
        self.find_open
    }

    pub fn text(&self) -> String {
        self.ed.text()
    }

    pub fn rev(&self) -> u64 {
        self.ed.rev()
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    pub fn set_metrics(&mut self, m: Metrics) {
        self.metrics = Some(m);
    }

    pub fn metrics(&self) -> Option<Metrics> {
        self.metrics
    }

    /// The text area is `cols` x `rows` cells (the app measures it from the document; a
    /// `Resized` event only knows the window size).
    pub fn resize(&mut self, cols: usize, rows: usize, now_ms: u64) -> Vec<Out> {
        let o = self.ed.options();
        if (o.cols, o.rows) == (cols.max(1), rows.max(1)) {
            return vec![];
        }
        self.run(
            Cmd::Resize {
                cols: cols.max(1),
                rows: rows.max(1),
            },
            now_ms,
        )
    }

    /// Recovery file path, if configured.
    pub fn recovery_path(&self) -> Option<PathBuf> {
        let dir = self.cfg.state_dir.as_ref()?;
        let name: String = self
            .cfg
            .view
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        Some(dir.join("editor").join(format!("{name}.md")))
    }

    /// When [`Host::poll`] can next produce something.
    pub fn deadline(&self) -> Option<u64> {
        self.due
    }

    // ---- inputs ----

    /// The `open` event (text as loaded).
    pub fn open(&mut self) -> Vec<Out> {
        vec![self.event(EditorEvent::Open, None, None)]
    }

    /// Due output at `now_ms` (call on every poll).
    pub fn poll(&mut self, now_ms: u64) -> Vec<Out> {
        match self.due {
            Some(due) if due <= now_ms => {
                self.due = None;
                if self.ed.rev() == self.sent_rev {
                    return vec![];
                }
                self.write_recovery();
                vec![self.event(EditorEvent::Changed, None, None)]
            }
            _ => vec![],
        }
    }

    pub fn shell(&mut self, ev: &ShellEvent, now_ms: u64) -> Vec<Out> {
        if self.closed {
            return vec![];
        }
        match ev {
            ShellEvent::Key(k) => self.key(k, now_ms),
            ShellEvent::Text(t) => self.text_in(t, now_ms),
            ShellEvent::Preedit { text, cursor } => {
                let cmd = Cmd::Preedit {
                    text: text.clone(),
                    cursor: cursor.map(|(b, _)| b),
                };
                self.run(cmd, now_ms)
            }
            ShellEvent::Pointer { x, y, pressed } => self.pointer(*x, *y, *pressed, now_ms),
            ShellEvent::Scroll(lines) => {
                let n = lines.round() as isize;
                if n == 0 || self.overlay.is_some() {
                    return vec![];
                }
                self.run(Cmd::Scroll(n), now_ms)
            }
            ShellEvent::Resized { width, height, .. } => {
                let Some(m) = self.metrics else { return vec![] };
                let cols = (((*width as f32) - m.x0).max(0.0) / m.cell_w).floor() as usize;
                let rows = (((*height as f32) - m.y0).max(0.0) / m.cell_h).floor() as usize;
                self.run(
                    Cmd::Resize {
                        cols: cols.max(1),
                        rows: rows.max(1),
                    },
                    now_ms,
                )
            }
            ShellEvent::ToplevelClosed => self.close(),
            ShellEvent::Outside | ShellEvent::Wake => vec![],
        }
    }

    /// A plugin message; anything but `PluginMsg::Editor` for this view is ignored.
    pub fn plugin(&mut self, msg: &PluginMsg, now_ms: u64) -> Vec<Out> {
        let PluginMsg::Editor {
            view,
            text,
            status,
            title,
            list,
            ext,
        } = msg
        else {
            return vec![];
        };
        if view != &self.cfg.view || self.closed {
            return vec![];
        }
        let EditorExt {
            keys,
            syntax,
            read_only,
            placeholder,
            base_rev,
            cursor,
            close,
        } = ext;
        if let Some(keys) = keys {
            self.keys = keys.iter().map(|k| norm_key(k)).collect();
        }
        if let Some(s) = syntax {
            self.ed.set_syntax(edit_syntax(*s));
        }
        self.ed.set_read_only(*read_only);
        if let Some(p) = placeholder {
            self.placeholder = Some(p.clone());
        }
        if let Some(t) = title {
            self.title = t.clone();
        }
        if let Some(s) = status {
            self.status = if s.is_empty() { None } else { Some(s.clone()) };
        }
        if let Some(list) = list {
            self.overlay = (!list.is_empty()).then(|| Overlay {
                items: list.clone(),
                selected: 0,
            });
        }
        if let Some(text) = text {
            self.apply_text(text, *base_rev, *cursor);
        } else if let Some(c) = cursor {
            self.ed.set_cursor_chars(c.line as usize, c.col as usize);
        }
        let _ = now_ms;
        if *close {
            return self.close();
        }
        vec![]
    }

    /// The editing core, to read from.
    pub fn editor(&self) -> &E {
        &self.ed
    }

    /// Edit through the core itself (whole-line commands, replace); a change is announced like
    /// a typed one.
    pub fn edit<R>(&mut self, now_ms: u64, f: impl FnOnce(&mut E) -> R) -> R {
        let before = self.ed.rev();
        let r = f(&mut self.ed);
        if self.ed.rev() != before {
            self.host_status = None;
            self.due = Some(now_ms + DEBOUNCE_MS);
        }
        r
    }

    /// Show `text` in the status line until the next edit.
    pub fn note(&mut self, text: &str) {
        self.host_status = (!text.is_empty()).then(|| text.to_string());
    }

    /// The query typed into the find bar.
    pub fn find_query(&self) -> &str {
        &self.find_query
    }

    // ---- internals ----

    fn apply_text(&mut self, text: &str, base_rev: Option<u64>, cursor: Option<Cursor>) {
        if text == self.ed.text() {
            if let Some(c) = cursor {
                self.ed.set_cursor_chars(c.line as usize, c.col as usize);
            }
            return;
        }
        if text.len() > palette_edit::MAX_TEXT {
            self.host_status = Some(TOO_LARGE.into());
            return;
        }
        let fresh = match base_rev {
            Some(r) => self.ed.rev() == r,
            None => self.ed.rev() == self.sent_rev,
        };
        if !fresh {
            self.host_status = Some(KEPT_YOURS.into());
            return;
        }
        self.ed.set_text(text);
        if let Some(c) = cursor {
            self.ed.set_cursor_chars(c.line as usize, c.col as usize);
        }
        // The plugin's own text is not echoed back as `changed`.
        self.sent_rev = self.ed.rev();
        self.due = None;
        self.host_status = None;
    }

    fn event(&mut self, ev: EditorEvent, key: Option<String>, item: Option<String>) -> Out {
        let (line, col) = self.ed.cursor_chars();
        let rev = self.ed.rev();
        self.sent_rev = rev;
        self.due = None;
        Out::Msg(HostMsg::Editor {
            view: self.cfg.view.clone(),
            event: ev,
            text: Some(self.ed.text()),
            key,
            item,
            ext: HostEditorExt {
                rev: Some(rev),
                cursor: Some(Cursor {
                    line: line as u32,
                    col: col as u32,
                }),
            },
        })
    }

    fn key(&mut self, k: &PaletteKey, now_ms: u64) -> Vec<Out> {
        let s = k.to_string();
        if self.overlay.is_some() {
            return self.overlay_key(&s);
        }
        if self.find_open {
            return self.find_key(&s, now_ms);
        }
        if self.keys.contains(&s) {
            return vec![self.event(EditorEvent::Key, Some(s), None)];
        }
        match s.as_str() {
            "esc" => return self.close(),
            "ctrl+s" => {
                let out = self.event(EditorEvent::Save, None, None);
                self.write_recovery();
                return vec![out];
            }
            "ctrl+e" => return vec![Out::External(self.ed.text())],
            _ => {}
        }
        match palette_edit::keys::command(&s) {
            Some(cmd) => self.run(cmd, now_ms),
            None => vec![],
        }
    }

    fn overlay_key(&mut self, s: &str) -> Vec<Out> {
        let Some(o) = self.overlay.as_mut() else {
            return vec![];
        };
        let last = o.items.len().saturating_sub(1);
        match s {
            "esc" => self.overlay = None,
            "up" | "ctrl+p" => o.selected = o.selected.saturating_sub(1),
            "down" | "ctrl+n" => o.selected = (o.selected + 1).min(last),
            "home" => o.selected = 0,
            "end" => o.selected = last,
            "enter" => {
                let id = o.items.get(o.selected).map(|i| i.id.clone());
                self.overlay = None;
                if let Some(id) = id {
                    return vec![self.event(EditorEvent::Pick, None, Some(id))];
                }
            }
            _ => {}
        }
        vec![]
    }

    fn find_key(&mut self, s: &str, now_ms: u64) -> Vec<Out> {
        let cmd = match s {
            "esc" | "enter" => {
                self.find_open = false;
                FindCmd::Accept
            }
            "down" | "ctrl+n" => FindCmd::Next,
            "up" | "ctrl+p" => FindCmd::Prev,
            "backspace" => {
                self.find_query.pop();
                FindCmd::Query(self.find_query.clone())
            }
            _ => return vec![],
        };
        self.run(Cmd::Find(cmd), now_ms)
    }

    fn text_in(&mut self, t: &str, now_ms: u64) -> Vec<Out> {
        if self.overlay.is_some() {
            return vec![];
        }
        if self.find_open {
            self.find_query.push_str(t);
            let q = self.find_query.clone();
            return self.run(Cmd::Find(FindCmd::Query(q)), now_ms);
        }
        self.run(Cmd::Insert(t.to_string()), now_ms)
    }

    fn pointer(&mut self, x: f32, y: f32, pressed: Option<bool>, now_ms: u64) -> Vec<Out> {
        let Some(m) = self.metrics else { return vec![] };
        if self.overlay.is_some() {
            return vec![];
        }
        let row = ((y - m.y0) / m.cell_h).floor().max(0.0) as usize;
        let cell = ((x - m.x0) / m.cell_w).floor().max(0.0) as usize;
        match pressed {
            Some(true) => {
                self.button_down = true;
                let count = match self.last_click {
                    Some((t, at, n))
                        if now_ms.saturating_sub(t) <= CLICK_MS && at == (row, cell) =>
                    {
                        n % 3 + 1
                    }
                    _ => 1,
                };
                self.last_click = Some((now_ms, (row, cell), count));
                self.run(
                    Cmd::Click {
                        row,
                        cell,
                        extend: false,
                        count,
                    },
                    now_ms,
                )
            }
            Some(false) => {
                self.button_down = false;
                vec![]
            }
            None if self.button_down => self.run(Cmd::Drag { row, cell }, now_ms),
            None => vec![],
        }
    }

    /// Run one editor command; arm the debounce, handle clipboard and the size cap.
    fn run(&mut self, cmd: Cmd, now_ms: u64) -> Vec<Out> {
        match &cmd {
            Cmd::Find(FindCmd::Open) => {
                self.find_open = true;
                self.find_query.clear();
            }
            Cmd::Find(FindCmd::Close | FindCmd::Accept) => self.find_open = false,
            _ => {}
        }
        let before = self.ed.rev();
        let mut out = self.ed.command(cmd, now_ms);
        let mut res = vec![];
        if self.ed.rev() != before {
            if self.ed.text().len() > self.cfg.max_text {
                let _ = self.ed.command(Cmd::Undo, now_ms);
                self.host_status = Some(TOO_LARGE.into());
                out.changed.text = false;
            } else {
                self.host_status = None;
                out.changed.text = true;
                self.due = Some(now_ms + DEBOUNCE_MS);
            }
        }
        if let Some(text) = out.clipboard.take() {
            res.push(Out::Effect(Effect::Copy {
                text,
                keep: true,
                secret: false,
            }));
        }
        res
    }

    fn close(&mut self) -> Vec<Out> {
        if self.closed {
            return vec![];
        }
        let hidden = self.event(EditorEvent::Hidden, None, None);
        self.closed = true;
        if self.recovery
            && let Some(p) = self.recovery_path()
        {
            let _ = std::fs::remove_file(p);
            self.recovery = false;
        }
        vec![hidden, Out::Close]
    }

    fn write_recovery(&mut self) {
        let Some(p) = self.recovery_path() else {
            return;
        };
        if let Some(dir) = p.parent()
            && !make_private_dir(dir)
        {
            return;
        }
        if write_private(&p, self.ed.text().as_bytes()).is_ok() {
            self.recovery = true;
        }
    }
}

pub(crate) fn make_private_dir(dir: &std::path::Path) -> bool {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .is_ok()
}

/// Unique temp (0600, `create_new`, so no symlink is followed) then rename over `p`.
pub(crate) fn write_private(p: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let name = p.file_name().map(|n| n.to_string_lossy().into_owned());
    let tmp = p.with_file_name(format!(
        ".{}.{}-{nanos}.tmp",
        name.unwrap_or_default(),
        std::process::id()
    ));
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    let done = f.write_all(bytes);
    drop(f);
    done.and_then(|_| std::fs::rename(&tmp, p))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
}

fn edit_syntax(s: Syntax) -> palette_edit::Syntax {
    match s {
        Syntax::Plain => palette_edit::Syntax::Plain,
        Syntax::Markdown => palette_edit::Syntax::Markdown,
    }
}

/// `Ctrl+Shift+S` and `ctrl+shift+s` are the same key; unknown strings stay as typed.
fn norm_key(k: &str) -> String {
    k.parse::<PaletteKey>()
        .map(|p| p.to_string())
        .unwrap_or_else(|_| k.to_lowercase())
}

#[cfg(test)]
mod tests {
    #[test]
    fn private_write_mode_and_replace() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("editor");
        assert!(make_private_dir(&dir));
        assert_eq!(
            std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let p = dir.join("v.md");
        write_private(&p, b"a").unwrap();
        write_private(&p, b"b").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"b");
        assert_eq!(
            std::fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    }

    use super::*;
    use palette_core::proto::Item;

    /// Appends at the end; enough to drive the host without palette-edit's behaviour.
    struct Fake {
        text: String,
        hist: Vec<String>,
        rev: u64,
        cur: (usize, usize),
        ro: bool,
        opts: Options,
        cmds: Vec<Cmd>,
    }

    impl Fake {
        fn new(text: &str) -> Fake {
            Fake {
                text: text.into(),
                hist: vec![],
                rev: 0,
                cur: (0, 0),
                ro: false,
                opts: Options::default(),
                cmds: vec![],
            }
        }
        fn set(&mut self, t: String) {
            self.hist.push(std::mem::replace(&mut self.text, t));
            self.rev += 1;
        }
    }

    impl Core for Fake {
        fn command(&mut self, cmd: Cmd, _now: u64) -> Outcome {
            self.cmds.push(cmd.clone());
            let mut o = Outcome::default();
            match cmd {
                Cmd::Insert(t) if !self.ro => {
                    let n = format!("{}{}", self.text, t);
                    self.set(n);
                }
                Cmd::Copy | Cmd::Cut => o.clipboard = Some("sel".into()),
                Cmd::Undo => {
                    if let Some(p) = self.hist.pop() {
                        self.text = p;
                        self.rev += 1;
                    }
                }
                _ => {}
            }
            o
        }
        fn set_text(&mut self, text: &str) {
            self.set(text.into());
        }
        fn text(&self) -> String {
            self.text.clone()
        }
        fn rev(&self) -> u64 {
            self.rev
        }
        fn cursor_chars(&self) -> (usize, usize) {
            self.cur
        }
        fn set_cursor_chars(&mut self, l: usize, c: usize) {
            self.cur = (l, c);
        }
        fn set_syntax(&mut self, s: palette_edit::Syntax) {
            self.opts.syntax = s;
        }
        fn set_read_only(&mut self, ro: bool) {
            self.ro = ro;
            self.opts.read_only = ro;
        }
        fn options(&self) -> Options {
            self.opts
        }
        fn set_options(&mut self, o: Options) {
            self.opts = o;
        }
        fn frame(&mut self) -> Frame {
            Frame::default()
        }
    }

    fn host(keys: &[&str]) -> Host<Fake> {
        let mut cfg = Config::new("kh.braindump");
        cfg.keys = keys.iter().map(|s| s.to_string()).collect();
        Host::with_core(cfg, Fake::new(""))
    }

    fn key(h: &mut Host<Fake>, k: &str, now: u64) -> Vec<Out> {
        h.shell(&ShellEvent::Key(k.parse().unwrap()), now)
    }

    fn ed(out: &Out) -> (EditorEvent, Option<&str>, Option<&str>, Option<u64>) {
        match out {
            Out::Msg(HostMsg::Editor {
                event,
                text,
                key,
                ext,
                ..
            }) => (*event, text.as_deref(), key.as_deref(), ext.rev),
            o => panic!("not an editor msg: {o:?}"),
        }
    }

    fn plugin(ext: EditorExt, text: Option<&str>) -> PluginMsg {
        PluginMsg::Editor {
            view: "kh.braindump".into(),
            text: text.map(Into::into),
            status: None,
            title: None,
            list: None,
            ext,
        }
    }

    #[test]
    fn key_routing_declared_then_table_then_builtin() {
        // (keys declared, key pressed, expected)
        let mut h = host(&["Ctrl+Shift+S", "ctrl+s"]);
        let o = key(&mut h, "ctrl+shift+s", 0);
        assert_eq!(ed(&o[0]).0, EditorEvent::Key);
        assert_eq!(ed(&o[0]).2, Some("ctrl+shift+s"));
        // declared ctrl+s is a key, not a save
        assert_eq!(ed(&key(&mut h, "ctrl+s", 0)[0]).0, EditorEvent::Key);
        // undeclared: ctrl+s = save
        let mut h = host(&[]);
        h.shell(&ShellEvent::Text("a".into()), 0);
        let o = key(&mut h, "ctrl+s", 5);
        assert_eq!(ed(&o[0]), (EditorEvent::Save, Some("a"), None, Some(1)));
        assert_eq!(h.deadline(), None, "save cancels the debounce");
        // unknown key = nothing; ctrl+e = external
        assert!(key(&mut h, "ctrl+q", 0).is_empty());
        assert_eq!(key(&mut h, "ctrl+e", 0), vec![Out::External("a".into())]);
    }

    #[test]
    fn debounce_400ms_and_no_duplicates() {
        let mut h = host(&[]);
        h.shell(&ShellEvent::Text("a".into()), 1000);
        assert_eq!(h.deadline(), Some(1400));
        assert!(h.poll(1399).is_empty());
        h.shell(&ShellEvent::Text("b".into()), 1300);
        assert_eq!(h.deadline(), Some(1700), "typing re-arms");
        assert!(h.poll(1699).is_empty());
        let o = h.poll(1700);
        assert_eq!(ed(&o[0]), (EditorEvent::Changed, Some("ab"), None, Some(2)));
        assert!(h.poll(9999).is_empty());
        assert_eq!(h.deadline(), None);
    }

    #[test]
    fn any_event_with_text_cancels_pending_changed() {
        let mut h = host(&["ctrl+k"]);
        h.shell(&ShellEvent::Text("a".into()), 0);
        let o = key(&mut h, "ctrl+k", 100);
        assert_eq!(ed(&o[0]).1, Some("a"));
        assert!(h.poll(500).is_empty());
    }

    #[test]
    fn esc_closes_with_final_text_and_find_bar_first() {
        let mut h = host(&[]);
        h.shell(&ShellEvent::Text("hi".into()), 0);
        // find open: Esc only closes the bar
        h.shell(&ShellEvent::Key("ctrl+f".parse().unwrap()), 0);
        h.run(Cmd::Find(FindCmd::Open), 0);
        assert!(h.find_open());
        assert!(key(&mut h, "esc", 1).is_empty());
        assert!(!h.find_open());
        assert!(h.ed.cmds.contains(&Cmd::Find(FindCmd::Accept)));
        let o = key(&mut h, "esc", 2);
        assert_eq!(ed(&o[0]), (EditorEvent::Hidden, Some("hi"), None, Some(1)));
        assert_eq!(o[1], Out::Close);
        assert!(h.is_closed());
        assert!(key(&mut h, "esc", 3).is_empty());
    }

    #[test]
    fn toplevel_closed_and_plugin_close() {
        let mut h = host(&[]);
        let o = h.shell(&ShellEvent::ToplevelClosed, 0);
        assert_eq!(ed(&o[0]).0, EditorEvent::Hidden);
        let mut h = host(&[]);
        let o = h.plugin(
            &plugin(
                EditorExt {
                    close: true,
                    ..Default::default()
                },
                Some("z"),
            ),
            0,
        );
        assert_eq!(ed(&o[0]), (EditorEvent::Hidden, Some("z"), None, Some(1)));
        assert_eq!(o[1], Out::Close);
    }

    #[test]
    fn base_rev_accept_or_drop() {
        // (typed first, base_rev, expect text, expect status)
        let cases: &[(bool, Option<u64>, &str, Option<&str>)] = &[
            (false, None, "P", None),
            (true, None, "x", Some(KEPT_YOURS)),
            (true, Some(1), "P", None),
            (true, Some(0), "x", Some(KEPT_YOURS)),
            (false, Some(0), "P", None),
        ];
        for (typed, base, want, status) in cases {
            let mut h = host(&[]);
            if *typed {
                h.shell(&ShellEvent::Text("x".into()), 0);
            }
            let ext = EditorExt {
                base_rev: *base,
                ..Default::default()
            };
            h.plugin(&plugin(ext, Some("P")), 0);
            assert_eq!(h.text(), *want, "{typed} {base:?}");
            assert_eq!(h.status(), *status, "{typed} {base:?}");
        }
    }

    #[test]
    fn applied_plugin_text_is_not_echoed_and_edit_clears_status() {
        let mut h = host(&[]);
        h.plugin(&plugin(EditorExt::default(), Some("P")), 0);
        assert_eq!(h.deadline(), None);
        h.shell(&ShellEvent::Text("x".into()), 0);
        h.plugin(&plugin(EditorExt::default(), Some("Q")), 1);
        assert_eq!(h.status(), Some(KEPT_YOURS));
        h.shell(&ShellEvent::Text("y".into()), 2);
        assert_eq!(h.status(), None);
        // after a sent event the plugin may push again
        h.poll(500);
        h.plugin(&plugin(EditorExt::default(), Some("Q")), 600);
        assert_eq!(h.text(), "Q");
    }

    #[test]
    fn keys_override_and_ext_fields() {
        let mut h = host(&["ctrl+k"]);
        let ext = EditorExt {
            keys: Some(vec!["ctrl+j".into()]),
            read_only: true,
            placeholder: Some("type".into()),
            syntax: Some(Syntax::Markdown),
            cursor: Some(Cursor { line: 2, col: 3 }),
            ..Default::default()
        };
        let mut m = plugin(ext, None);
        if let PluginMsg::Editor { title, status, .. } = &mut m {
            *title = Some("T".into());
            *status = Some("s".into());
        }
        h.plugin(&m, 0);
        assert_eq!(ed(&key(&mut h, "ctrl+j", 0)[0]).0, EditorEvent::Key);
        assert!(
            key(&mut h, "ctrl+k", 0).is_empty(),
            "old manifest key no longer declared"
        );
        assert!(h.read_only());
        assert_eq!(h.placeholder(), Some("type"));
        assert_eq!(h.title(), "T");
        assert_eq!(h.status(), Some("s"));
        assert_eq!(h.ed.cur, (2, 3));
        assert_eq!(h.ed.opts.syntax, palette_edit::Syntax::Markdown);
        // events carry the cursor
        let o = key(&mut h, "ctrl+j", 0);
        match &o[0] {
            Out::Msg(HostMsg::Editor { ext, .. }) => {
                assert_eq!(ext.cursor, Some(Cursor { line: 2, col: 3 }))
            }
            _ => panic!(),
        }
    }

    fn item(id: &str) -> Item {
        serde_json::from_value(serde_json::json!({"id": id, "title": id})).unwrap()
    }

    #[test]
    fn list_overlay_pick() {
        let mut h = host(&[]);
        let mut m = plugin(EditorExt::default(), None);
        if let PluginMsg::Editor { list, .. } = &mut m {
            *list = Some(vec![item("a"), item("b"), item("c")]);
        }
        h.plugin(&m, 0);
        assert_eq!(h.overlay().unwrap().selected, 0);
        key(&mut h, "down", 0);
        key(&mut h, "down", 0);
        key(&mut h, "down", 0);
        assert_eq!(h.overlay().unwrap().selected, 2);
        key(&mut h, "up", 0);
        // typing and editor keys do not reach the buffer
        assert!(h.shell(&ShellEvent::Text("z".into()), 0).is_empty());
        assert_eq!(h.rev(), 0);
        let o = key(&mut h, "enter", 0);
        assert_eq!(h.overlay(), None);
        match &o[0] {
            Out::Msg(HostMsg::Editor { event, item, .. }) => {
                assert_eq!(*event, EditorEvent::Pick);
                assert_eq!(item.as_deref(), Some("b"));
            }
            _ => panic!(),
        }
        // Esc closes the overlay only
        h.plugin(&m, 0);
        assert!(key(&mut h, "esc", 0).is_empty());
        assert!(h.overlay().is_none() && !h.is_closed());
    }

    #[test]
    fn copy_and_cut_become_copy_effect() {
        let mut h = host(&[]);
        let o = h.run(Cmd::Copy, 0);
        assert_eq!(
            o,
            vec![Out::Effect(Effect::Copy {
                text: "sel".into(),
                keep: true,
                secret: false
            })]
        );
    }

    #[test]
    fn recovery_file_written_on_changed_removed_on_close() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = Config::new("kh.braindump");
        cfg.state_dir = Some(dir.path().to_path_buf());
        let mut h = Host::with_core(cfg, Fake::new(""));
        let p = h.recovery_path().unwrap();
        assert_eq!(p, dir.path().join("editor/kh.braindump.md"));
        h.shell(&ShellEvent::Text("abc".into()), 0);
        assert!(!p.exists());
        h.poll(400);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "abc");
        h.shell(&ShellEvent::Text("d".into()), 500);
        key(&mut h, "ctrl+s", 501);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "abcd");
        key(&mut h, "esc", 502);
        assert!(!p.exists());
    }

    #[test]
    fn over_cap_is_refused_with_status() {
        let mut h = host(&[]);
        let big = "x".repeat(palette_edit::MAX_TEXT + 1);
        h.plugin(&plugin(EditorExt::default(), Some(&big)), 0);
        assert_eq!(h.status(), Some(TOO_LARGE));
        assert_eq!(h.text(), "");
        // typing past the cap is undone
        h.ed.text = "x".repeat(palette_edit::MAX_TEXT);
        h.shell(&ShellEvent::Text("y".into()), 0);
        assert_eq!(h.text().len(), palette_edit::MAX_TEXT);
        assert_eq!(h.status(), Some(TOO_LARGE));
        assert_eq!(h.deadline(), None);
    }

    #[test]
    fn pointer_scroll_resize_map_to_cells() {
        let mut h = host(&[]);
        h.set_metrics(Metrics {
            x0: 10.0,
            y0: 20.0,
            cell_w: 8.0,
            cell_h: 16.0,
        });
        h.shell(
            &ShellEvent::Pointer {
                x: 27.0,
                y: 55.0,
                pressed: Some(true),
            },
            0,
        );
        h.shell(
            &ShellEvent::Pointer {
                x: 35.0,
                y: 55.0,
                pressed: None,
            },
            0,
        );
        h.shell(
            &ShellEvent::Pointer {
                x: 35.0,
                y: 55.0,
                pressed: Some(false),
            },
            0,
        );
        h.shell(
            &ShellEvent::Pointer {
                x: 99.0,
                y: 99.0,
                pressed: None,
            },
            0,
        );
        h.shell(&ShellEvent::Scroll(2.4), 0);
        h.shell(
            &ShellEvent::Resized {
                width: 410,
                height: 404,
                scale: 1.0,
            },
            0,
        );
        assert_eq!(
            h.ed.cmds,
            vec![
                Cmd::Click {
                    row: 2,
                    cell: 2,
                    extend: false,
                    count: 1
                },
                Cmd::Drag { row: 2, cell: 3 },
                Cmd::Scroll(2),
                Cmd::Resize { cols: 50, rows: 24 },
            ]
        );
    }

    #[test]
    fn find_bar_text_goes_to_query() {
        let mut h = host(&[]);
        h.run(Cmd::Find(FindCmd::Open), 0);
        h.shell(&ShellEvent::Text("ab".into()), 0);
        key(&mut h, "backspace", 0);
        key(&mut h, "down", 0);
        assert_eq!(h.rev(), 0, "find text never edits the buffer");
        assert_eq!(
            &h.ed.cmds[1..],
            &[
                Cmd::Find(FindCmd::Query("ab".into())),
                Cmd::Find(FindCmd::Query("a".into())),
                Cmd::Find(FindCmd::Next)
            ]
        );
    }

    #[test]
    fn open_event_and_foreign_view_ignored() {
        let mut h = host(&[]);
        assert_eq!(
            ed(&h.open()[0]),
            (EditorEvent::Open, Some(""), None, Some(0))
        );
        let mut m = plugin(EditorExt::default(), Some("no"));
        if let PluginMsg::Editor { view, .. } = &mut m {
            *view = "other.view".into();
        }
        assert!(h.plugin(&m, 0).is_empty());
        assert_eq!(h.text(), "");
    }

    #[test]
    fn pointer_double_triple_click_and_resize_cells() {
        let mut h = host(&[]);
        h.set_metrics(Metrics {
            x0: 0.0,
            y0: 0.0,
            cell_w: 10.0,
            cell_h: 10.0,
        });
        let press = |h: &mut Host<Fake>, x: f32, now: u64| {
            for p in [Some(true), Some(false)] {
                h.shell(
                    &ShellEvent::Pointer {
                        x,
                        y: 5.0,
                        pressed: p,
                    },
                    now,
                );
            }
        };
        for (x, now) in [
            (5.0, 0),
            (5.0, 100),
            (5.0, 200),
            (5.0, 300),
            (5.0, 1000),
            (25.0, 1100),
        ] {
            press(&mut h, x, now);
        }
        let counts: Vec<u8> =
            h.ed.cmds
                .iter()
                .filter_map(|c| match c {
                    Cmd::Click { count, .. } => Some(*count),
                    _ => None,
                })
                .collect();
        assert_eq!(counts, vec![1, 2, 3, 1, 1, 1]);
        h.ed.cmds.clear();
        h.resize(40, 12, 0);
        h.ed.opts.cols = 40;
        h.ed.opts.rows = 12;
        h.resize(40, 12, 0);
        assert_eq!(h.ed.cmds, vec![Cmd::Resize { cols: 40, rows: 12 }]);
    }
}
