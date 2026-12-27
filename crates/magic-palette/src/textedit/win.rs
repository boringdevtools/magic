//! One editor window without its window: the file, what is unsaved, the bars that ask for
//! something, and which key does what. Text editing itself is `editor_host` (the braindump's).

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use palette_core::model::Row;
use palette_core::proto::Effect;
use palette_edit::{Cmd, FindCmd, Frame, Sel};

use super::files::{self, Entry, Kind, Place};
use super::lang::{self, Code};
use super::store::{Left, Store, ZOOM_MAX, ZOOM_MIN};
use crate::app::{Stamp, changed_on_disk, disk_stamp, line_ends, load_text, write_atomic};
use crate::editor_host::{Config, Host, Metrics, Out};
use crate::shell::ShellEvent;
use crate::ui::edit_doc::{Chrome, PromptBar, RowToks, Shape, Switcher};

/// Largest file the editor opens.
pub const MAX: usize = 8 << 20;
/// Text whose words are counted with every key.
const COUNT_WORDS: usize = 256 << 10;

/// What the window's owner has to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Copy(String),
    /// Another window, with a file or empty.
    Window(Option<PathBuf>),
    Quit,
}

/// The bar at the top.
#[derive(Debug, Clone, PartialEq)]
enum Ask {
    Open {
        rows: Vec<Entry>,
        sel: usize,
        /// Files of the project, read once.
        project: Vec<PathBuf>,
    },
    SaveAs {
        quit: bool,
    },
    /// That file exists already.
    Overwrite {
        path: PathBuf,
        quit: bool,
    },
    Line,
    /// Every command; Enter runs it.
    Commands {
        sel: usize,
    },
    Close,
    /// Someone else wrote the file since it was read.
    Conflict {
        quit: bool,
    },
    /// Unsaved text of an earlier window.
    Restore(Left),
}

/// `(name, key)`: the list behind Ctrl+K.
const COMMANDS: &[(&str, &str)] = &[
    ("Save", "ctrl+s"),
    ("Save as…", "ctrl+shift+s"),
    ("Open…", "ctrl+o"),
    ("New window", "ctrl+n"),
    ("Find", "ctrl+f"),
    ("Replace", "ctrl+h"),
    ("Go to line…", "ctrl+g"),
    ("Undo", "ctrl+z"),
    ("Redo", "ctrl+shift+z"),
    ("Select all", "ctrl+a"),
    ("Move lines up", "alt+up"),
    ("Move lines down", "alt+down"),
    ("Duplicate lines", "ctrl+shift+d"),
    ("Delete lines", "ctrl+shift+k"),
    ("Comment lines", "ctrl+/"),
    ("Larger text", "ctrl++"),
    ("Smaller text", "ctrl+-"),
    ("Normal text size", "ctrl+0"),
    ("Close", "ctrl+w"),
];

/// `ctrl+shift+s` as `Ctrl Shift S`.
fn keycap(k: &str) -> String {
    let (mods, last) = match k.strip_suffix("++") {
        Some(m) => (m, "+"),
        None => k.rsplit_once('+').unwrap_or(("", k)),
    };
    let cap = |w: &str| {
        let mut c = w.chars();
        c.next()
            .map(|f| f.to_uppercase().chain(c).collect::<String>())
            .unwrap_or_default()
    };
    mods.split('+')
        .chain([last])
        .filter(|w| !w.is_empty())
        .map(cap)
        .collect::<Vec<_>>()
        .join(" ")
}

pub struct Win {
    host: Host,
    path: Option<PathBuf>,
    /// The text on disk, with `\n`.
    saved: String,
    crlf: bool,
    stamp: Stamp,
    /// `(revision, unsaved)`.
    dirty: std::cell::Cell<(u64, bool)>,
    ask: Option<Ask>,
    input: String,
    /// The replacement field of the find bar, and whether it has the caret.
    replace: Option<(String, bool)>,
    code: Option<Code>,
    prose: bool,
    place: Place,
    store: Store,
    pub zoom: f64,
}

fn now_s() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// `3 min ago`.
fn ago(s: i64) -> String {
    match s {
        ..60 => "just now".into(),
        60..3600 => format!("{} min ago", s / 60),
        3600..86_400 => format!("{} h ago", s / 3600),
        _ => format!("{} d ago", s / 86_400),
    }
}

/// A file name from the first line with text: `# Shopping list` is `shopping-list.md`.
fn name_from(text: &str) -> String {
    let line = text.lines().find(|l| l.chars().any(char::is_alphanumeric));
    let mut name = String::new();
    for c in line.unwrap_or("").chars().take(60) {
        if c.is_alphanumeric() {
            name.extend(c.to_lowercase());
        } else if !name.is_empty() && !name.ends_with('-') {
            name.push('-');
        }
    }
    let name = name.trim_end_matches('-');
    format!("{}.md", if name.is_empty() { "note" } else { name })
}

/// What Enter does in a list item: the start of the next one, or `None` for an item without
/// text, which ends the list.
fn next_item(line: &str) -> Option<Option<String>> {
    let indent = &line[..line.len() - line.trim_start().len()];
    let rest = &line[indent.len()..];
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let (marker, len) = if let Some(m) = ["- ", "* ", "+ "].iter().find(|m| rest.starts_with(**m)) {
        (m.to_string(), 2)
    } else if (1..=9).contains(&digits) && rest[digits..].starts_with(". ") {
        let n: u64 = rest[..digits].parse().ok()?;
        (format!("{}. ", n + 1), digits + 2)
    } else {
        return None;
    };
    let mut body = &rest[len..];
    let mut start = format!("{indent}{marker}");
    if let Some(b) = ["[ ] ", "[x] ", "[X] "]
        .iter()
        .find_map(|b| body.strip_prefix(b))
    {
        body = b;
        start.push_str("[ ] ");
    }
    Some((!body.trim().is_empty()).then_some(start))
}

impl Win {
    pub fn new(store: Store, place: Place) -> Win {
        let mut cfg = Config::new("edit");
        cfg.max_text = MAX;
        let zoom = store.load().zoom;
        let mut w = Win {
            host: Host::new(cfg, ""),
            path: None,
            saved: String::new(),
            crlf: false,
            stamp: None,
            dirty: Default::default(),
            ask: None,
            input: String::new(),
            replace: None,
            code: None,
            prose: true,
            place,
            store,
            zoom,
        };
        w.dress();
        w
    }

    /// Offer what an earlier window left unsaved.
    fn look_for_left(&mut self) {
        if let Some(l) = self.store.left(self.path.as_deref()) {
            if l.text == self.saved {
                let _ = std::fs::remove_file(&l.file);
            } else {
                self.ask(Ask::Restore(l));
            }
        }
    }

    /// An empty window; the text of one that ended unsaved is offered.
    pub fn start_empty(&mut self) {
        self.look_for_left();
    }

    /// Read `path` into this window; `line` is 1-based.
    pub fn open(&mut self, path: &Path, line: Option<usize>) -> Result<(), String> {
        let path = std::fs::canonicalize(path)
            .unwrap_or_else(|_| self.place.resolve(&path.display().to_string()));
        let stamp = disk_stamp(&path);
        let text = load_text(&path, MAX)?;
        // Told apart without writing: a file one may not write opens to read.
        let locked = stamp.is_some()
            && std::fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .is_err_and(|e| {
                    matches!(
                        e.kind(),
                        std::io::ErrorKind::PermissionDenied
                            | std::io::ErrorKind::ReadOnlyFilesystem
                    )
                });
        self.crlf = text.contains("\r\n");
        self.saved = text.replace("\r\n", "\n");
        self.stamp = stamp;
        let mut cfg = Config::new("edit");
        cfg.max_text = MAX;
        let size = self.host.editor().options();
        (cfg.cols, cfg.rows) = (size.cols, size.rows);
        let metrics = self.host.metrics();
        self.host = Host::new(cfg, &self.saved);
        if let Some(m) = metrics {
            self.host.set_metrics(m);
        }
        self.host.edit(0, |e| e.set_read_only(locked));
        self.dirty = Default::default();
        if let Some(d) = path.parent() {
            self.place.cwd = d.to_path_buf();
        }
        if stamp.is_some() {
            self.store.opened(&path);
        }
        self.path = Some(path);
        self.replace = None;
        self.dress();
        if let Some(l) = line {
            self.go_to(l);
        }
        if stamp.is_none() {
            self.host.note("new file");
        }
        self.look_for_left();
        Ok(())
    }

    /// Look and colours that go with the file's kind.
    fn dress(&mut self) {
        let first = self.host.editor().buffer().line(0).to_string();
        self.prose = lang::prose(self.path.as_deref());
        self.code = lang::code(self.path.as_deref(), &first).map(Code::new);
        self.prose &= self.code.is_none();
        let syntax = match self.prose {
            true => palette_edit::Syntax::Markdown,
            false => palette_edit::Syntax::Plain,
        };
        self.host.edit(0, |e| e.set_syntax(syntax));
    }

    // ---- state ----

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn text(&self) -> String {
        self.host.text()
    }

    pub fn host(&mut self) -> &mut Host {
        &mut self.host
    }

    pub fn unsaved(&self) -> bool {
        let rev = self.host.rev();
        let (r, d) = self.dirty.get();
        if r == rev {
            return d;
        }
        let ed = self.host.editor().buffer();
        let d = ed.len_bytes() != self.saved.len() || ed.text() != self.saved;
        self.dirty.set((rev, d));
        d
    }

    /// Nothing typed, nothing opened: another file can take this window.
    fn untouched(&self) -> bool {
        self.path.is_none() && self.host.editor().buffer().len_bytes() == 0
    }

    fn name(&self) -> String {
        match &self.path {
            Some(p) => p
                .file_name()
                .map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into()),
            None => "Untitled".into(),
        }
    }

    /// Window title: `● main.rs (~/src/app)`.
    pub fn title(&self) -> String {
        let dot = if self.unsaved() { "● " } else { "" };
        match self.path.as_deref().and_then(Path::parent) {
            Some(d) => format!("{dot}{} ({})", self.name(), self.place.show(d)),
            None => format!("{dot}{}", self.name()),
        }
    }

    pub fn shape(&self) -> Shape {
        let lines = self.host.editor().buffer().line_count();
        Shape {
            numbers: (!self.prose).then(|| (lines.ilog10() as usize + 1).max(3)),
        }
    }

    /// The visible rows and the colours of their words.
    pub fn frame(&mut self) -> (Frame, Vec<RowToks>) {
        let frame = self.host.frame();
        let toks = match &mut self.code {
            Some(c) => {
                c.sync(self.host.editor().buffer());
                self.host.edit(0, |e| c.rows(e, &frame))
            }
            None => vec![],
        };
        (frame, toks)
    }

    pub fn chrome(&self) -> Chrome {
        let (line, col) = self.host.position();
        let ed = self.host.editor();
        let mut place = format!("Ln {line}, Col {col}");
        let selected = ed.selected_text().chars().count();
        if selected > 0 {
            place.push_str(&format!(" · {selected} selected"));
        } else if self.prose && ed.buffer().len_bytes() <= COUNT_WORDS {
            let n = self.host.word_count();
            place.push_str(&format!(" · {n} {}", if n == 1 { "word" } else { "words" }));
        }
        if let Some(c) = &self.code {
            place = format!("{} · {place}", c.name());
        }
        let hints = match self.host.find_open() && self.ask.is_none() {
            true if self.replace.as_ref().is_some_and(|r| r.1) => {
                vec![("Replace", "Enter"), ("All", "Ctrl Enter"), ("Find", "Tab")]
            }
            true => vec![
                ("Next", "Enter"),
                ("Previous", "Shift Enter"),
                ("Done", "Esc"),
            ],
            false => vec![
                ("Save", "Ctrl S"),
                ("Open", "Ctrl O"),
                ("Commands", "Ctrl K"),
            ],
        };
        Chrome {
            status: self.host.status().unwrap_or_default().to_string(),
            read_only: self.host.read_only(),
            placeholder: String::new(),
            switcher: self.switcher(),
            title: self.name(),
            unsaved: self.unsaved(),
            place: Some(place),
            hints: hints
                .into_iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect(),
            prompt: self.prompt(),
            replace: self.replace.clone().filter(|_| self.host.find_open()),
            ..Chrome::default()
        }
    }

    fn prompt(&self) -> Option<PromptBar> {
        let bar = |label: &str, input: bool, note: &str| {
            Some(PromptBar {
                label: label.into(),
                input: input.then(|| self.input.clone()),
                note: note.into(),
            })
        };
        match self.ask.as_ref()? {
            Ask::Open { .. } => bar("Open", true, ""),
            Ask::SaveAs { .. } => bar("Save as", true, ""),
            Ask::Overwrite { path, .. } => {
                let label = format!("{} exists", self.place.show(path));
                bar(&label, false, "Enter: replace it   Esc: back")
            }
            Ask::Line => {
                let n = self.host.editor().buffer().line_count();
                bar("Go to line", true, &format!("of {n}"))
            }
            Ask::Commands { .. } => bar("Command", true, ""),
            Ask::Close => {
                let label = format!("Save {}?", self.name());
                bar(&label, false, "Enter: save   D: do not save   Esc: stay")
            }
            Ask::Conflict { .. } => bar(
                "Changed on disk by something else",
                false,
                "Enter: save mine   L: load theirs   Esc: back",
            ),
            Ask::Restore(l) => {
                let label = format!("Unsaved text, {}", ago(now_s() - l.at));
                bar(
                    &label,
                    false,
                    "Enter: bring it back   D: delete it   Esc: later",
                )
            }
        }
    }

    fn commands(&self) -> Vec<(&'static str, &'static str)> {
        let q = self.input.to_lowercase();
        let has = |n: &str| q.split_whitespace().all(|w| n.to_lowercase().contains(w));
        COMMANDS.iter().filter(|c| has(c.0)).copied().collect()
    }

    fn switcher(&self) -> Option<Switcher> {
        let (rows, sel): (Vec<Row>, usize) = match self.ask.as_ref()? {
            Ask::Open { rows, sel, .. } => (rows.iter().map(|e| self.entry_row(e)).collect(), *sel),
            Ask::Commands { sel } => {
                let row = |(name, key): (&str, &str)| Row {
                    title: name.into(),
                    subtitle: Some(keycap(key)),
                    ..Row::default()
                };
                (self.commands().into_iter().map(row).collect(), *sel)
            }
            _ => return None,
        };
        (!rows.is_empty()).then_some(Switcher {
            rows,
            selected: Some(sel),
        })
    }

    fn entry_row(&self, e: &Entry) -> Row {
        let name = e.path.file_name().unwrap_or_default().to_string_lossy();
        let dir = e.path.parent().map(|d| self.place.show(d));
        Row {
            title: match e.kind {
                Kind::File => name.into(),
                Kind::Dir => format!("{name}/"),
                Kind::New => format!("New file {name}"),
            },
            subtitle: dir,
            ..Row::default()
        }
    }

    // ---- events ----

    pub fn deadline(&self) -> Option<u64> {
        self.host.deadline()
    }

    /// Due work: unsaved text goes to the store, so that a crash or logout loses nothing.
    pub fn poll(&mut self, now: u64) {
        if !self.host.poll(now).is_empty() {
            match self.unsaved() {
                true => self.store.keep(self.path(), &self.text(), now_s()),
                false => self.store.forget(self.path()),
            }
        }
    }

    pub fn set_area(&mut self, m: Metrics, cols: usize, rows: usize, now: u64) {
        self.host.set_metrics(m);
        self.host.resize(cols, rows, now);
    }

    pub fn event(&mut self, ev: &ShellEvent, now: u64) -> Vec<Action> {
        match ev {
            ShellEvent::Key(k) => self.key(&k.to_string(), ev, now),
            ShellEvent::Text(t) if self.ask.is_some() => self.ask_text(t, now),
            ShellEvent::Text(t) => {
                if let Some((r, true)) = self.replace.as_mut().filter(|_| self.host.find_open()) {
                    r.extend(t.chars().filter(|c| !c.is_control()));
                    return vec![];
                }
                self.pass(ev, now)
            }
            ShellEvent::ToplevelClosed => self.close(),
            ShellEvent::Pointer { .. } | ShellEvent::Preedit { .. } if self.ask.is_some() => vec![],
            _ => self.pass(ev, now),
        }
    }

    /// To the text itself.
    fn pass(&mut self, ev: &ShellEvent, now: u64) -> Vec<Action> {
        let outs = self.host.shell(ev, now);
        if !self.host.find_open() {
            self.replace = None;
        }
        outs.into_iter()
            .filter_map(|o| match o {
                Out::Effect(Effect::Copy { text, .. }) => Some(Action::Copy(text)),
                _ => None,
            })
            .collect()
    }

    fn command(&mut self, cmd: Cmd, now: u64) {
        self.host.edit(now, |e| e.command(cmd, now));
    }

    fn key(&mut self, k: &str, ev: &ShellEvent, now: u64) -> Vec<Action> {
        if self.ask.is_some() {
            return self.ask_key(k, now);
        }
        if self.host.find_open()
            && let Some(done) = self.find_key(k, now)
        {
            return done;
        }
        match k {
            "ctrl+s" => return self.save(false, false),
            "ctrl+shift+s" => self.ask_save_as(false),
            "ctrl+o" => {
                let project = self.place.project();
                self.ask(Ask::Open {
                    rows: vec![],
                    sel: 0,
                    project,
                });
                self.list();
            }
            "ctrl+n" => return vec![Action::Window(None)],
            "ctrl+w" | "ctrl+q" => return self.close(),
            "ctrl+g" => self.ask(Ask::Line),
            "ctrl+k" => self.ask(Ask::Commands { sel: 0 }),
            "ctrl+h" => {
                self.replace = Some((String::new(), false));
                return self.pass(&ShellEvent::Key("ctrl+f".parse().expect("a key")), now);
            }
            "ctrl++" | "ctrl+=" | "ctrl+shift++" | "ctrl+shift+=" => self.set_zoom(self.zoom + 0.1),
            "ctrl+-" => self.set_zoom(self.zoom - 0.1),
            "ctrl+0" => self.set_zoom(1.0),
            "alt+up" | "alt+down" => {
                let down = k == "alt+down";
                self.host.edit(now, |e| e.move_lines(down, now));
            }
            "ctrl+shift+d" => drop(self.host.edit(now, |e| e.duplicate_lines(now))),
            "ctrl+shift+k" => drop(self.host.edit(now, |e| e.delete_lines(now))),
            // With Shift where `/` is on 7, and what VS Code uses on a German keyboard.
            "ctrl+/" | "ctrl+shift+/" | "ctrl+#" => {
                let (open, close) = lang::comment(self.path.as_deref(), self.code.as_ref());
                self.host.edit(now, |e| e.toggle_comment(open, close, now));
            }
            "enter" if self.prose && self.list_item(now) => {}
            // The braindump closes with Esc and has $EDITOR behind Ctrl+E.
            "esc" => {
                let at = self.host.editor().sel().head;
                self.host.edit(now, |e| e.set_sel(Sel::caret(at)));
            }
            "ctrl+e" => {}
            _ => return self.pass(ev, now),
        }
        vec![]
    }

    /// Enter in a list: the next item, or the end of the list.
    fn list_item(&mut self, now: u64) -> bool {
        let ed = self.host.editor();
        let sel = ed.sel();
        let line = ed.buffer().line(sel.head.line);
        if !sel.is_empty() || sel.head.col < line.len() || self.host.read_only() {
            return false;
        }
        match next_item(line) {
            None => return false,
            Some(Some(start)) => self.command(Cmd::Insert(format!("\n{start}")), now),
            Some(None) => {
                let mut start = sel.head;
                start.col = 0;
                self.host
                    .edit(now, |e| e.replace_range(start, sel.head, "", now));
            }
        }
        true
    }

    fn set_zoom(&mut self, z: f64) {
        self.zoom = ((z * 10.0).round() / 10.0).clamp(ZOOM_MIN, ZOOM_MAX);
        self.store.set_zoom(self.zoom);
    }

    /// Keys of the find bar; `None` = as in the braindump.
    fn find_key(&mut self, k: &str, now: u64) -> Option<Vec<Action>> {
        let in_replace = self.replace.as_ref().is_some_and(|r| r.1);
        match k {
            "enter" if in_replace => {
                let text = self.replace.clone().unwrap_or_default().0;
                self.host.edit(now, |e| e.replace_match(&text, now));
            }
            "ctrl+enter" if self.replace.is_some() => {
                let text = self.replace.clone().unwrap_or_default().0;
                let (n, _) = self.host.edit(now, |e| e.replace_matches(&text, now));
                self.host.note(&format!("{n} replaced"));
            }
            "backspace" if in_replace => {
                if let Some(r) = &mut self.replace {
                    r.0.pop();
                }
            }
            "tab" | "shift+tab" | "ctrl+h" => {
                let r = self.replace.get_or_insert((String::new(), false));
                r.1 = !r.1;
            }
            "enter" | "ctrl+f" => self.command(Cmd::Find(FindCmd::Next), now),
            "shift+enter" => self.command(Cmd::Find(FindCmd::Prev), now),
            // Keys that work without closing the bar first.
            "ctrl+z" => self.command(Cmd::Undo, now),
            "ctrl+shift+z" => self.command(Cmd::Redo, now),
            "ctrl+s" => return Some(self.save(false, false)),
            "ctrl+w" | "ctrl+q" => return Some(self.close()),
            _ => {
                let out = self.pass(&ShellEvent::Key(k.parse().ok()?), now);
                return Some(out);
            }
        }
        Some(vec![])
    }

    // ---- bars ----

    fn ask(&mut self, a: Ask) {
        self.input.clear();
        self.ask = Some(a);
    }

    fn ask_save_as(&mut self, quit: bool) {
        self.ask(Ask::SaveAs { quit });
        self.input = match &self.path {
            Some(p) => self.place.show(p),
            None => {
                // A key starts the editor in the home directory: documents are at home there.
                let docs = self.place.home.join("Documents");
                let dir = match self.place.cwd == self.place.home && docs.is_dir() {
                    true => docs,
                    false => self.place.cwd.clone(),
                };
                self.place.show(&dir.join(name_from(&self.text())))
            }
        };
    }

    /// The rows for what is typed.
    fn list(&mut self) {
        let recents = self.store.load().recents;
        if let Some(Ask::Open { rows, sel, project }) = &mut self.ask {
            *rows = files::entries(&self.input, &self.place, &recents, project);
            rows.retain(|e| Some(&e.path) != self.path.as_ref());
            *sel = 0;
        }
        if let Some(Ask::Commands { sel }) = &mut self.ask {
            *sel = 0;
        }
    }

    fn ask_text(&mut self, t: &str, _now: u64) -> Vec<Action> {
        match (&self.ask, t) {
            (Some(Ask::Close), "d" | "D") => {
                self.store.forget(self.path());
                return vec![Action::Quit];
            }
            (Some(Ask::Conflict { .. }), "l" | "L") => {
                self.ask = None;
                self.reload();
            }
            (Some(Ask::Restore(l)), "d" | "D") => {
                let _ = std::fs::remove_file(&l.file);
                self.ask = None;
            }
            (Some(Ask::Line), _) => self.input.extend(t.chars().filter(char::is_ascii_digit)),
            (Some(Ask::Open { .. } | Ask::SaveAs { .. } | Ask::Commands { .. }), _) => {
                self.input.extend(t.chars().filter(|c| !c.is_control()));
                self.list();
            }
            _ => {}
        }
        vec![]
    }

    fn ask_key(&mut self, k: &str, now: u64) -> Vec<Action> {
        let count = match &self.ask {
            Some(Ask::Open { rows, .. }) => rows.len(),
            Some(Ask::Commands { .. }) => self.commands().len(),
            _ => 0,
        };
        if let Some(Ask::Open { sel, .. } | Ask::Commands { sel }) = &mut self.ask {
            match k {
                "up" => *sel = sel.saturating_sub(1),
                "down" => *sel = (*sel + 1).min(count.saturating_sub(1)),
                _ => {}
            }
        }
        match k {
            "esc" => self.ask = None,
            "backspace" => {
                self.input.pop();
                self.list();
            }
            // One name of the path at a time.
            "ctrl+backspace" => {
                let cut = self.input.trim_end_matches('/').rfind('/');
                self.input.truncate(cut.map_or(0, |i| i + 1));
                self.list();
            }
            "tab" => self.complete(),
            "enter" => return self.answer(now),
            _ => {}
        }
        vec![]
    }

    /// Tab: the selected row (or the first match for "Save as") into the bar.
    fn complete(&mut self) {
        let hit = match &self.ask {
            Some(Ask::Open { rows, sel, .. }) => rows.get(*sel).cloned(),
            Some(Ask::SaveAs { .. }) => files::entries(&self.input, &self.place, &[], &[])
                .into_iter()
                .next(),
            _ => None,
        };
        if let Some(e) = hit {
            let slash = if e.kind == Kind::Dir { "/" } else { "" };
            self.input = format!("{}{slash}", self.place.show(&e.path));
            self.list();
        }
    }

    fn answer(&mut self, now: u64) -> Vec<Action> {
        let Some(ask) = self.ask.take() else {
            return vec![];
        };
        match ask {
            Ask::Open { rows, sel, project } => match rows.get(sel) {
                Some(e) if e.kind == Kind::Dir => {
                    self.ask = Some(Ask::Open { rows, sel, project });
                    self.complete();
                }
                Some(e) if self.untouched() => {
                    if let Err(e) = self.open(&e.path.clone(), None) {
                        self.host.note(&e);
                    }
                }
                Some(e) => return vec![Action::Window(Some(e.path.clone()))],
                None => {}
            },
            Ask::SaveAs { quit } => {
                let typed = self.input.trim();
                let path = self.place.resolve(typed);
                if typed.is_empty() || typed.ends_with('/') || path.is_dir() {
                    self.ask = Some(Ask::SaveAs { quit });
                } else if path.exists() && Some(&path) != self.path.as_ref() {
                    self.ask = Some(Ask::Overwrite { path, quit });
                } else {
                    return self.save_as(path, quit);
                }
            }
            Ask::Overwrite { path, quit } => return self.save_as(path, quit),
            Ask::Line => {
                if let Ok(n) = self.input.parse() {
                    self.go_to(n);
                }
            }
            Ask::Commands { sel } => {
                if let Some((_, key)) = self.commands().get(sel) {
                    let key = key.parse().expect("the table has keys");
                    return self.event(&ShellEvent::Key(key), now);
                }
            }
            Ask::Close => return self.save(true, false),
            Ask::Conflict { quit } => return self.save(quit, true),
            Ask::Restore(l) => {
                self.host.edit(now, |e| e.set_text(&l.text));
                self.host.note("brought back, not saved yet");
                self.store.keep(self.path(), &l.text, now_s());
                let _ = std::fs::remove_file(&l.file);
            }
        }
        vec![]
    }

    /// 1-based, in the middle of the window.
    pub fn go_to(&mut self, line: usize) {
        self.host.edit(0, |e| {
            e.set_cursor_chars(line.max(1) - 1, 0);
            e.scroll_caret_to(e.options().rows / 2);
        });
    }

    // ---- file ----

    /// The person wants to leave.
    fn close(&mut self) -> Vec<Action> {
        if self.unsaved() && !(self.path.is_none() && self.text().trim().is_empty()) {
            self.ask(Ask::Close);
            return vec![];
        }
        self.store.forget(self.path());
        vec![Action::Quit]
    }

    fn save_as(&mut self, path: PathBuf, quit: bool) -> Vec<Action> {
        self.store.forget(self.path());
        self.crlf &= self.path.is_some();
        self.stamp = disk_stamp(&path);
        self.host.edit(0, |e| e.set_read_only(false));
        if let Some(d) = path.parent() {
            if let Err(e) = std::fs::create_dir_all(d) {
                self.host
                    .note(&format!("not saved: {}: {e}", self.place.show(d)));
                return vec![];
            }
            self.place.cwd = d.to_path_buf();
        }
        self.path = Some(path);
        self.dress();
        self.save(quit, true)
    }

    /// Write the file; `force` = over someone else's change.
    fn save(&mut self, quit: bool, force: bool) -> Vec<Action> {
        let Some(path) = self.path.clone() else {
            self.ask_save_as(quit);
            return vec![];
        };
        if self.host.read_only() {
            self.host.note("read-only: Ctrl+Shift+S saves a copy");
            return vec![];
        }
        if !force
            && changed_on_disk(self.stamp, disk_stamp(&path))
            && self.on_disk().is_none_or(|t| t != self.saved)
        {
            self.ask(Ask::Conflict { quit });
            return vec![];
        }
        let text = self.text();
        // A new file gets the usual permissions, an existing one keeps its own.
        let made = match std::fs::File::create_new(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
            r => r.map(drop),
        };
        match made.and_then(|_| write_atomic(&path, &line_ends(&text, self.crlf))) {
            Ok(()) => {
                self.stamp = disk_stamp(&path);
                self.saved = text;
                self.dirty = Default::default();
                self.host.note("");
                self.store.forget(Some(&path));
                self.store.opened(&path);
                match quit {
                    true => vec![Action::Quit],
                    false => vec![],
                }
            }
            Err(e) => {
                self.host.note(&format!("not saved: {e}"));
                vec![]
            }
        }
    }

    fn on_disk(&self) -> Option<String> {
        let t = load_text(self.path.as_deref()?, MAX).ok()?;
        Some(t.replace("\r\n", "\n"))
    }

    fn reload(&mut self) {
        let Some(path) = self.path.clone() else {
            return;
        };
        let stamp = disk_stamp(&path);
        match load_text(&path, MAX) {
            Ok(t) => {
                self.crlf = t.contains("\r\n");
                self.saved = t.replace("\r\n", "\n");
                let text = self.saved.clone();
                self.host.edit(0, |e| e.set_text(&text));
                self.stamp = stamp;
                self.dirty = Default::default();
                self.store.forget(Some(&path));
                self.host.note("read again: it changed on disk");
            }
            Err(e) => self.host.note(&e),
        }
    }

    /// Look at the file again: a change by someone else (an agent, git) is read at once unless
    /// there is unsaved text. `true` = something to draw.
    pub fn check_disk(&mut self) -> bool {
        let Some(path) = &self.path else {
            return false;
        };
        let now = disk_stamp(path);
        if now == self.stamp {
            return false;
        }
        if now.is_none() {
            self.stamp = None;
            self.host.note("deleted on disk; saving writes it again");
            // Not a second time, and no longer the same as the file.
            self.saved.clear();
            self.dirty = Default::default();
            return true;
        }
        match self.on_disk() {
            Some(t) if t == self.saved => {
                self.stamp = now;
                false
            }
            _ if self.unsaved() => {
                // `stamp` stays: saving asks first.
                let msg = "changed on disk by something else";
                let news = self.host.status() != Some(msg);
                self.host.note(msg);
                news
            }
            _ => {
                self.reload();
                true
            }
        }
    }
}
