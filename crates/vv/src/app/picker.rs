//! Overlay pickers: fuzzy files (`Space f`), live grep (`Space /`), open buffers (`Space b`),
//! changed files (`Space c`), symbols, definitions and references; with a file preview when wide enough.

use super::{App, Focus, Overlay};
use crate::search::{self, GrepOpts, WalkOpts};
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Position, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};

const MAX_FILES: usize = 50_000;
const MAX_HITS: usize = 500;
const SHOWN: usize = 200;
/// Terminal width from which the preview pane shows.
const PREVIEW_FROM: u16 = 100;
const PREVIEW_BYTES: u64 = 1 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Files,
    Grep,
    Buffers,
    Changes,
    /// `Space s`.
    Symbols,
    /// `Space S`.
    Project,
    /// `gd` with several hits.
    Definitions,
    /// `gr`.
    References,
    /// `Space r`.
    Run,
}

#[derive(Debug, Clone)]
pub struct Item {
    pub label: String,
    /// What the query matches in symbol lists.
    pub key: String,
    pub path: PathBuf,
    /// 1-based line, 0 = none.
    pub line: usize,
    pub col: usize,
    /// Buffer index (Buffers kind).
    pub buf: usize,
}

#[derive(Debug, Clone)]
pub struct Picker {
    pub kind: Kind,
    pub query: String,
    pub items: Vec<Item>,
    pub sel: usize,
    all: Vec<Item>,
    paths: Vec<PathBuf>,
    root: PathBuf,
    cancel: Option<Arc<AtomicBool>>,
    rx: Option<Arc<Mutex<Receiver<search::Hit>>>>,
    walk: Option<Arc<Mutex<Receiver<Vec<PathBuf>>>>>,
    /// Project symbols still coming in.
    scan: Option<Arc<Mutex<Receiver<Vec<Item>>>>>,
    recent: Vec<PathBuf>,
    /// The `gr` word.
    word: String,
    /// Files searched in memory; their hits on disk are dropped.
    skip: Vec<PathBuf>,
    /// Last file read for the preview.
    preview: Option<(PathBuf, Arc<String>)>,
}

/// The start of a file, as text; a note for what cannot be shown.
fn read_preview(path: &Path) -> String {
    // Opening a pipe would block.
    if !path.is_file() {
        return "[not a regular file]".into();
    }
    let mut buf = Vec::new();
    let read = File::open(path).and_then(|f| f.take(PREVIEW_BYTES).read_to_end(&mut buf));
    if read.is_err() {
        "[unreadable]".into()
    } else if buf.iter().take(8192).any(|&b| b == 0) {
        "[binary file]".into()
    } else {
        String::from_utf8_lossy(&buf).into_owned()
    }
}

/// Printable, at most `width` chars.
pub(super) fn clip(s: &str, width: usize) -> String {
    s.chars()
        .flat_map(|c| {
            let n = if c == '\t' { 4 } else { 1 };
            std::iter::repeat_n(if c == '\t' { ' ' } else { c }, n)
        })
        .filter(|c| !c.is_control())
        .take(width)
        .collect()
}

enum Act {
    None,
    Close,
    Accept,
}

impl Picker {
    fn rel(root: &std::path::Path, p: &std::path::Path) -> String {
        p.strip_prefix(root).unwrap_or(p).display().to_string()
    }

    /// A fixed list, filtered by `key`.
    pub(super) fn list(kind: Kind, root: PathBuf, items: Vec<Item>) -> Picker {
        let mut p = Picker::blank(kind, root);
        p.paths = items.iter().map(|i| PathBuf::from(&i.key)).collect();
        p.all = items;
        p.refilter();
        p
    }

    /// More items will arrive on `rx` until it disconnects.
    pub(super) fn stream(&mut self, rx: Receiver<Vec<Item>>, cancel: Arc<AtomicBool>) {
        self.scan = Some(Arc::new(Mutex::new(rx)));
        self.cancel = Some(cancel);
    }

    /// Whole-word, case-sensitive grep for `word`; typing narrows the hits.
    /// `unsaved` buffers are searched as they are in memory.
    pub(super) fn refs(root: PathBuf, word: String, unsaved: &[(PathBuf, String)]) -> Picker {
        let mut p = Picker::blank(Kind::References, root);
        let edge = |c: Option<char>| {
            if c.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                r"\b"
            } else {
                ""
            }
        };
        let pattern = format!(
            "{}{}{}",
            edge(word.chars().next()),
            regex::escape(&word),
            edge(word.chars().last())
        );
        p.word = word;
        if let Ok(re) = regex::Regex::new(&pattern) {
            for (path, text) in unsaved {
                let rel = Self::rel(&p.root, path);
                for (n, line) in text.lines().enumerate() {
                    if p.all.len() >= MAX_HITS {
                        break;
                    }
                    let Some(m) = re.find(line) else { continue };
                    let col = line[..m.start()].chars().count();
                    p.all.push(Item {
                        label: format!("{rel}:{}: {}", n + 1, line.trim()),
                        key: String::new(),
                        path: path.clone(),
                        line: n + 1,
                        col,
                        buf: 0,
                    });
                }
                p.skip.push(path.clone());
            }
        }
        p.items = p.all.clone();
        p.grep(GrepOpts {
            pattern,
            regex: true,
            case_sensitive: true,
            max_hits: MAX_HITS,
            ..GrepOpts::default()
        });
        p
    }

    /// Starts the directory walk on a thread; `drain` delivers it.
    fn files(root: PathBuf, recent: Vec<PathBuf>) -> Picker {
        let mut p = Picker::blank(Kind::Files, root.clone());
        p.recent = recent;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let paths = search::walk(
                &root,
                &WalkOpts {
                    max_entries: MAX_FILES,
                    ..WalkOpts::default()
                },
            );
            let _ = tx.send(paths);
        });
        p.walk = Some(Arc::new(Mutex::new(rx)));
        p
    }

    fn indexing(&self) -> bool {
        self.walk.is_some() || self.scan.is_some()
    }

    fn set_paths(&mut self, mut paths: Vec<PathBuf>) {
        let mut first: Vec<PathBuf> = self
            .recent
            .iter()
            .filter(|p| p.starts_with(&self.root) && p.is_file())
            .cloned()
            .collect();
        paths.retain(|p| !first.contains(p));
        first.append(&mut paths);
        let paths = first;
        self.all = paths
            .iter()
            .map(|p| Item {
                label: Self::rel(&self.root, p),
                key: String::new(),
                path: p.clone(),
                line: 0,
                col: 0,
                buf: 0,
            })
            .collect();
        self.paths = paths;
        self.refilter();
    }

    fn blank(kind: Kind, root: PathBuf) -> Picker {
        Picker {
            kind,
            query: String::new(),
            items: Vec::new(),
            sel: 0,
            all: Vec::new(),
            paths: Vec::new(),
            root,
            cancel: None,
            rx: None,
            walk: None,
            scan: None,
            recent: Vec::new(),
            word: String::new(),
            skip: Vec::new(),
            preview: None,
        }
    }

    fn refilter(&mut self) {
        self.sel = 0;
        match self.kind {
            Kind::Files | Kind::Symbols | Kind::Project | Kind::Definitions | Kind::Run => {
                if self.query.is_empty() {
                    self.items = self.all.iter().take(SHOWN).cloned().collect();
                } else {
                    self.items = search::files(&self.paths, &self.query)
                        .into_iter()
                        .take(SHOWN)
                        .map(|(_, i)| self.all[i].clone())
                        .collect();
                }
            }
            Kind::Buffers | Kind::Changes | Kind::References => {
                let q = self.query.to_lowercase();
                self.items = self
                    .all
                    .iter()
                    .filter(|i| i.label.to_lowercase().contains(&q))
                    .cloned()
                    .collect();
            }
            Kind::Grep => self.start_grep(),
        }
        // The typed command is always the last row.
        if self.kind == Kind::Run && !self.query.trim().is_empty() {
            self.items.push(Item {
                label: format!("$ {}", self.query),
                key: self.query.clone(),
                path: PathBuf::new(),
                line: 0,
                col: 0,
                buf: super::run::TYPED,
            });
            self.sel = self.named_task().unwrap_or(self.items.len() - 1);
        }
    }

    /// The task the query names (its command starts with or contains it); a fuzzy hit is not
    /// enough to run instead of what was typed.
    fn named_task(&self) -> Option<usize> {
        let q = self.query.trim().to_lowercase();
        let tasks = &self.items[..self.items.len() - 1];
        let cmds: Vec<String> = tasks.iter().map(|i| i.key.to_lowercase()).collect();
        cmds.iter()
            .position(|c| c.starts_with(&q))
            .or_else(|| cmds.iter().position(|c| c.contains(&q)))
    }

    fn stop(&mut self) {
        if let Some(c) = self.cancel.take() {
            c.store(true, Ordering::Relaxed);
        }
        self.rx = None;
    }

    fn start_grep(&mut self) {
        self.stop();
        self.items.clear();
        if self.query.is_empty() {
            return;
        }
        self.grep(GrepOpts {
            pattern: self.query.clone(),
            max_hits: MAX_HITS,
            ..GrepOpts::default()
        });
    }

    fn grep(&mut self, opts: GrepOpts) {
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let root = self.root.clone();
        let flag = cancel.clone();
        std::thread::spawn(move || {
            search::grep(&root, &opts, &flag, |h| {
                let _ = tx.send(h);
            });
        });
        self.cancel = Some(cancel);
        self.rx = Some(Arc::new(Mutex::new(rx)));
    }

    fn drain_scan(&mut self) -> bool {
        let Some(rx) = self.scan.clone() else {
            return false;
        };
        let Ok(rx) = rx.lock() else { return false };
        let mut changed = false;
        loop {
            match rx.try_recv() {
                Ok(items) => {
                    self.paths
                        .extend(items.iter().map(|i| PathBuf::from(&i.key)));
                    self.all.extend(items);
                    changed = true;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.scan = None;
                    changed = true;
                    break;
                }
            }
        }
        if changed {
            let sel = self.sel;
            self.refilter();
            self.sel = sel.min(self.items.len().saturating_sub(1));
        }
        changed
    }

    /// Drain grep results; true if the list changed.
    fn drain(&mut self) -> bool {
        if let Some(w) = self.walk.clone() {
            let got = w.lock().ok().map(|r| r.try_recv());
            match got {
                Some(Ok(paths)) => {
                    self.walk = None;
                    self.set_paths(paths);
                    return true;
                }
                Some(Err(mpsc::TryRecvError::Empty)) => {}
                _ => self.walk = None,
            }
        }
        let Some(rx) = self.rx.clone() else {
            return self.drain_scan();
        };
        let Ok(rx) = rx.lock() else { return false };
        let mut changed = false;
        let refs = self.kind == Kind::References;
        let filter = if refs {
            self.query.to_lowercase()
        } else {
            String::new()
        };
        while self.items.len() < MAX_HITS {
            let Ok(h) = rx.try_recv() else { break };
            if self.skip.contains(&h.path) {
                continue;
            }
            let item = Item {
                label: format!(
                    "{}:{}: {}",
                    Self::rel(&self.root, &h.path),
                    h.line,
                    h.text.trim()
                ),
                key: String::new(),
                path: h.path,
                line: h.line,
                col: h.col,
                buf: 0,
            };
            if refs {
                self.all.push(item.clone());
            }
            if item.label.to_lowercase().contains(&filter) {
                self.items.push(item);
                changed = true;
            }
        }
        changed
    }

    fn paste(&mut self, s: &str) {
        if !s.is_empty() {
            self.query.push_str(s);
            self.refilter();
        }
    }

    fn key(&mut self, k: KeyEvent) -> Act {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let last = self.items.len().saturating_sub(1);
        match (k.code, ctrl) {
            (KeyCode::Esc, _) => return Act::Close,
            (KeyCode::Enter, _) => return Act::Accept,
            (KeyCode::Down, _) | (KeyCode::Char('n'), true) => self.sel = (self.sel + 1).min(last),
            (KeyCode::Up, _) | (KeyCode::Char('p'), true) => self.sel = self.sel.saturating_sub(1),
            (KeyCode::Backspace, _) => {
                if self.query.pop().is_some() {
                    self.refilter();
                }
            }
            (KeyCode::Char(c), false) => {
                self.query.push(c);
                self.refilter();
            }
            _ => {}
        }
        Act::None
    }
}

impl App {
    pub(super) fn open_picker(&mut self, kind: Kind) {
        let p = match kind {
            Kind::Changes => {
                let files = self.changed_files();
                let Some(files) = files.filter(|f| !f.is_empty()) else {
                    self.msg = match self.changed_files() {
                        Some(_) => "no changes".into(),
                        None if self.git_loading() => "git: status not loaded yet".into(),
                        None => "not a git repository".into(),
                    };
                    return;
                };
                let mut p = Picker::blank(Kind::Changes, self.root.clone());
                p.all = files
                    .into_iter()
                    .map(|(mark, path)| Item {
                        label: format!("{mark} {}", Picker::rel(&self.root, &path)),
                        path,
                        line: 0,
                        col: 0,
                        buf: 0,
                        key: String::new(),
                    })
                    .collect();
                p.refilter();
                p
            }
            Kind::Files => Picker::files(self.root.clone(), self.recent.clone()),
            Kind::Grep => Picker::blank(Kind::Grep, self.root.clone()),
            // The other kinds are built in `symbols.rs`.
            Kind::Symbols | Kind::Project | Kind::Definitions | Kind::References | Kind::Run => {
                return;
            }
            Kind::Buffers => {
                let mut p = Picker::blank(Kind::Buffers, self.root.clone());
                p.all = self
                    .bufs
                    .iter()
                    .enumerate()
                    .map(|(i, b)| Item {
                        label: format!(
                            "{}{}",
                            if b.dirty() { "+ " } else { "  " },
                            Picker::rel(&self.root, &b.path)
                        ),
                        key: String::new(),
                        path: b.path.clone(),
                        line: 0,
                        col: 0,
                        buf: i,
                    })
                    .collect();
                p.refilter();
                if let Some(i) = p.items.iter().position(|i| i.buf == self.cur) {
                    p.sel = i;
                }
                p
            }
        };
        self.overlay = Some(Overlay::Picker(Box::new(p)));
    }

    pub(super) fn picker_paste(&mut self, s: &str) {
        if let Some(Overlay::Picker(p)) = &mut self.overlay {
            p.paste(s);
        }
    }

    /// Picker key; returns false when the overlay is not a picker.
    pub(super) fn picker_key(&mut self, k: KeyEvent) -> bool {
        let Some(Overlay::Picker(p)) = &mut self.overlay else {
            return false;
        };
        match p.key(k) {
            Act::None => {}
            Act::Close => {
                p.stop();
                self.overlay = None;
            }
            Act::Accept => {
                let Some(Overlay::Picker(p)) = self.overlay.take() else {
                    return true;
                };
                let mut p = p;
                p.stop();
                let Some(it) = p.items.get(p.sel).cloned() else {
                    return true;
                };
                if p.kind == Kind::Run {
                    self.run_item(&it);
                    return true;
                }
                self.record_jump();
                if p.kind == Kind::Buffers {
                    if it.buf < self.bufs.len() && it.buf != self.cur {
                        self.cur = it.buf;
                        self.reset_modal();
                    }
                } else if p.kind == Kind::Changes {
                    if !it.path.exists() {
                        self.msg = format!("{}: deleted", Picker::rel(&self.root, &it.path));
                        return true;
                    }
                    self.open_file(&it.path);
                    // Not when the open failed and another buffer is still current.
                    if self.current().is_some_and(|b| b.path == it.path) {
                        self.jump_to_first_hunk();
                    }
                } else if it.line > 0 {
                    self.show(&it.path, it.line - 1, it.col);
                } else {
                    self.open_file(&it.path);
                }
                if !self.bufs.is_empty() {
                    self.focus = Focus::Editor;
                }
            }
        }
        true
    }

    /// Drain background results; true when a redraw is needed.
    pub fn tick(&mut self) -> bool {
        let git = self.git_tick();
        let disk = self.disk_tick();
        let found = match &mut self.overlay {
            Some(Overlay::Picker(p)) => p.drain(),
            _ => false,
        };
        let def = self.definition_tick();
        let comp = self.completion_tick();
        let replace = self.replace_tick() | self.apply_tick();
        let output = self.output_tick();
        git || disk || found || def || comp || replace || output
    }

    pub(super) fn draw_picker(&mut self, f: &mut Frame) {
        let st = self.styles;
        let Some(Overlay::Picker(p)) = &mut self.overlay else {
            return;
        };
        let a = f.area();
        let wide = a.width >= PREVIEW_FROM;
        let w = if wide {
            a.width - a.width / 10
        } else {
            (a.width * 4 / 5).max(a.width.min(20)).min(a.width)
        };
        let h = (a.height * 3 / 4).max(a.height.min(5)).min(a.height);
        let r = Rect::new(a.x + (a.width - w) / 2, a.y + (a.height - h) / 2, w, h);
        f.render_widget(Clear, r);
        let title = match p.kind {
            Kind::Changes => "changes> ".into(),
            Kind::Files => "files> ".into(),
            Kind::Grep => "grep> ".into(),
            Kind::Buffers => "buffers> ".into(),
            Kind::Symbols => "symbols> ".into(),
            Kind::Project => "project symbols> ".into(),
            Kind::Definitions => "definitions> ".into(),
            Kind::References => format!("refs {}> ", p.word),
            Kind::Run => "run> ".into(),
        };
        let q = format!("{title}{}", p.query);
        let note = if p.indexing() { "  indexing…" } else { "" };
        let qw = q.chars().count() as u16;
        let mut lines = vec![Line::from(vec![
            Span::styled(q, st.bold),
            Span::styled(note, st.muted),
        ])];
        let rows = (r.height as usize).saturating_sub(1);
        let start = p.sel.saturating_sub(rows.saturating_sub(1));
        let preview = wide && p.kind != Kind::Run;
        let lw = if preview { r.width * 2 / 5 } else { r.width };
        for (i, it) in p.items.iter().enumerate().skip(start).take(rows) {
            let t = clip(&it.label, (lw as usize).saturating_sub(3));
            let style = if i == p.sel { st.bold } else { st.fg };
            lines.push(Line::from(Span::styled(
                format!("{} {t}", if i == p.sel { '>' } else { ' ' }),
                style,
            )));
        }
        f.render_widget(Paragraph::new(lines), r);
        f.set_cursor_position(Position::new(r.x + qw.min(r.width.saturating_sub(1)), r.y));
        let Some(it) = p.items.get(p.sel).filter(|_| preview && rows > 0) else {
            return;
        };
        let pr = Rect::new(r.x + lw, r.y + 1, r.width - lw, r.height - 1);
        // Line numbers refer to the buffer when the file is open.
        let open = self.bufs.iter().find(|b| b.path == it.path && !b.read_only);
        let text = match (&p.preview, open) {
            (_, Some(_)) => Arc::default(),
            (Some((path, text)), None) if *path == it.path => text.clone(),
            _ => {
                let text = Arc::new(read_preview(&it.path));
                p.preview = Some((it.path.clone(), text.clone()));
                text
            }
        };
        let hit = it.line.checked_sub(1);
        let first = hit.map_or(0, |l| l.saturating_sub(rows / 2));
        let window: Vec<&str> = match open {
            Some(b) => {
                let buf = b.editor.buffer();
                (first..buf.line_count().min(first + rows))
                    .map(|i| buf.line(i))
                    .collect()
            }
            None => text.lines().skip(first).take(rows).collect(),
        };
        let width = (pr.width as usize).saturating_sub(7);
        let lines: Vec<Line> = window
            .iter()
            .enumerate()
            .map(|(i, l)| {
                let n = first + i;
                let style = if Some(n) == hit { st.sel } else { st.fg };
                Line::from(vec![
                    Span::styled(format!("│{:>5} ", n + 1), st.muted),
                    Span::styled(clip(l, width), style),
                ])
            })
            .collect();
        f.render_widget(Paragraph::new(lines), pr);
    }
}
