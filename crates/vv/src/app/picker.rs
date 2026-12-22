//! Overlay pickers: fuzzy files (`Space f`), live grep (`Space /`), open buffers (`Space b`),
//! changed files (`Space c`).

use super::{App, Focus, Overlay};
use crate::search::{self, GrepOpts, WalkOpts};
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Position, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};

const MAX_FILES: usize = 50_000;
const MAX_HITS: usize = 500;
const SHOWN: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Files,
    Grep,
    Buffers,
    Changes,
}

#[derive(Debug, Clone)]
pub struct Item {
    pub label: String,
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

    /// Starts the directory walk on a thread; `drain` delivers it.
    fn files(root: PathBuf) -> Picker {
        let mut p = Picker::blank(Kind::Files, root.clone());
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
        self.walk.is_some()
    }

    fn set_paths(&mut self, paths: Vec<PathBuf>) {
        self.all = paths
            .iter()
            .map(|p| Item {
                label: Self::rel(&self.root, p),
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
        }
    }

    fn refilter(&mut self) {
        self.sel = 0;
        match self.kind {
            Kind::Files => {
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
            Kind::Buffers | Kind::Changes => {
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
    }

    fn stop_grep(&mut self) {
        if let Some(c) = self.cancel.take() {
            c.store(true, Ordering::Relaxed);
        }
        self.rx = None;
    }

    fn start_grep(&mut self) {
        self.stop_grep();
        self.items.clear();
        if self.query.is_empty() {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let opts = GrepOpts {
            pattern: self.query.clone(),
            max_hits: MAX_HITS,
            ..GrepOpts::default()
        };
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
            return false;
        };
        let Ok(rx) = rx.lock() else { return false };
        let mut changed = false;
        while self.items.len() < MAX_HITS {
            let Ok(h) = rx.try_recv() else { break };
            self.items.push(Item {
                label: format!(
                    "{}:{}: {}",
                    Self::rel(&self.root, &h.path),
                    h.line,
                    h.text.trim()
                ),
                path: h.path,
                line: h.line,
                col: h.col,
                buf: 0,
            });
            changed = true;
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
                    })
                    .collect();
                p.refilter();
                p
            }
            Kind::Files => Picker::files(self.root.clone()),
            Kind::Grep => Picker::blank(Kind::Grep, self.root.clone()),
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
                p.stop_grep();
                self.overlay = None;
            }
            Act::Accept => {
                let Some(Overlay::Picker(p)) = self.overlay.take() else {
                    return true;
                };
                let mut p = p;
                p.stop_grep();
                let Some(it) = p.items.get(p.sel).cloned() else {
                    return true;
                };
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
                } else {
                    self.open_file(&it.path);
                    if it.line > 0
                        && let Some(b) = self.bufs.get_mut(self.cur)
                        && b.path == it.path
                    {
                        b.editor.set_cursor_chars(it.line - 1, it.col);
                    }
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
        let picked = match &mut self.overlay {
            Some(Overlay::Picker(p)) => p.drain(),
            _ => false,
        };
        git | picked
    }

    pub(super) fn draw_picker(&self, f: &mut Frame) {
        let Some(Overlay::Picker(p)) = &self.overlay else {
            return;
        };
        let a = f.area();
        let w = (a.width * 4 / 5).max(a.width.min(20)).min(a.width);
        let h = (a.height * 3 / 4).max(a.height.min(5)).min(a.height);
        let r = Rect::new(a.x + (a.width - w) / 2, a.y + (a.height - h) / 2, w, h);
        f.render_widget(Clear, r);
        let title = match p.kind {
            Kind::Files => "files> ",
            Kind::Grep => "grep> ",
            Kind::Buffers => "buffers> ",
            Kind::Changes => "changes> ",
        };
        let q = format!("{title}{}", p.query);
        let note = if p.indexing() { "  indexing…" } else { "" };
        let qw = q.chars().count() as u16;
        let mut lines = vec![Line::from(vec![
            Span::styled(q, self.styles.bold),
            Span::styled(note, self.styles.muted),
        ])];
        let rows = (r.height as usize).saturating_sub(1);
        let start = p.sel.saturating_sub(rows.saturating_sub(1));
        for (i, it) in p.items.iter().enumerate().skip(start).take(rows) {
            let t: String = it
                .label
                .chars()
                .take((r.width as usize).saturating_sub(2))
                .collect();
            let st = if i == p.sel {
                self.styles.bold
            } else {
                self.styles.fg
            };
            lines.push(Line::from(Span::styled(
                format!("{} {t}", if i == p.sel { '>' } else { ' ' }),
                st,
            )));
        }
        f.render_widget(Paragraph::new(lines), r);
        f.set_cursor_position(Position::new(r.x + qw.min(r.width.saturating_sub(1)), r.y));
    }
}
