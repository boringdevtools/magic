//! Overlay pickers: fuzzy files (`Space f`), live grep (`Space /`), open buffers (`Space b`),
//! changed files (`Space c`), symbols, definitions and references; with a file preview when wide enough.

use super::popup::popup;
use super::style::Styles;
use super::{App, Focus, Overlay};
use crate::hl::{self, Lang, Tok};
use crate::search::{self, GrepOpts, WalkOpts};
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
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
/// Lines lexed above the preview window to get comments and strings right.
const LOOK_BACK: usize = 200;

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
    /// Fuzzy matches before the cut to `SHOWN`.
    found: usize,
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

/// Printable (tabs expanded), at most `width` cells, in runs of equal style; `style` gets the
/// char index and byte offset.
fn runs(s: &str, width: usize, style: impl Fn(usize, usize) -> Style) -> Vec<Span<'static>> {
    let mut out: Vec<Span> = Vec::new();
    let mut used = 0;
    let mut utf8 = [0; 4];
    for (i, (at, c)) in s.char_indices().enumerate() {
        let (text, w) = match c {
            '\t' => ("    ", 4.min(width - used)),
            c if c.is_control() => continue,
            c => {
                let t: &str = c.encode_utf8(&mut utf8);
                (t, Span::raw(t).width())
            }
        };
        if used + w > width || (c == '\t' && w == 0) {
            break;
        }
        used += w;
        let text = if c == '\t' { &text[..w] } else { text };
        let st = style(i, at);
        match out.last_mut() {
            Some(last) if last.style == st => last.content.to_mut().push_str(text),
            _ => out.push(Span::styled(text.to_string(), st)),
        }
    }
    out
}

/// Printable, at most `width` cells.
pub(super) fn clip(s: &str, width: usize) -> String {
    runs(s, width, |_, _| Style::new())
        .into_iter()
        .map(|s| s.content.into_owned())
        .collect()
}

/// Char indices of the first case-insensitive `needle` in `hay`, from char `from` on.
fn substring(hay: &str, needle: &str, from: usize) -> Vec<usize> {
    let low = |c: char| c.to_lowercase().next().unwrap_or(c);
    let h: Vec<char> = hay.chars().map(low).collect();
    let n: Vec<char> = needle.chars().map(low).collect();
    if n.is_empty() || from >= h.len() {
        return Vec::new();
    }
    h[from..]
        .windows(n.len())
        .position(|w| w == n)
        .map_or_else(Vec::new, |i| (from + i..from + i + n.len()).collect())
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
            found: 0,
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

    fn title(&self) -> String {
        match self.kind {
            Kind::Changes => "Changed files".into(),
            Kind::Files => "Find file".into(),
            Kind::Grep => "Grep".into(),
            Kind::Buffers => "Buffers".into(),
            Kind::Symbols => "Symbols".into(),
            Kind::Project => "Project symbols".into(),
            Kind::Definitions => "Definitions".into(),
            Kind::References => format!("References: {}", clip(&self.word, 40)),
            Kind::Run => "Run".into(),
        }
    }

    /// `shown/total` for the prompt row.
    fn count(&self) -> String {
        match self.kind {
            Kind::Grep => {
                let more = if self.items.len() >= MAX_HITS {
                    "+"
                } else {
                    ""
                };
                format!("{}{more}", self.items.len())
            }
            Kind::Buffers | Kind::Changes | Kind::References => {
                format!("{}/{}", self.items.len(), self.all.len())
            }
            _ => format!("{}/{}", self.found, self.all.len()),
        }
    }

    /// One list row: directory / location part muted, matched chars marked.
    fn row(&self, it: &Item, selected: bool, width: usize, st: &Styles) -> Line<'static> {
        let label = it.label.as_str();
        let chars = |bytes: usize| label[..bytes].chars().count();
        // Chars in `muted` are dimmed.
        let mut muted = 0..0;
        let matched = match self.kind {
            Kind::Files => {
                muted = 0..label.rfind('/').map_or(0, |i| chars(i + 1));
                search::positions(label, &self.query)
            }
            Kind::Buffers | Kind::Changes => {
                // A two-char mark comes before the path.
                muted = 2..label.rfind('/').map_or(0, |i| chars(i + 1));
                substring(label, &self.query, 2)
            }
            Kind::Grep | Kind::References => {
                let at = format!("{}:{}: ", Self::rel(&self.root, &it.path), it.line);
                let skip = if label.starts_with(&at) {
                    at.chars().count()
                } else {
                    0
                };
                muted = 0..skip;
                let needle = if self.query.is_empty() {
                    &self.word
                } else {
                    &self.query
                };
                substring(label, needle, skip)
            }
            _ if !it.key.is_empty() && label.starts_with(&it.key) => {
                muted = it.key.chars().count()..label.chars().count();
                search::positions(&it.key, &self.query)
            }
            _ => Vec::new(),
        };
        let base = if selected { st.sel } else { Style::new() };
        let bar = if selected {
            Span::styled("▌ ", base.patch(st.bar))
        } else {
            Span::raw("  ")
        };
        let mut spans = vec![bar];
        spans.extend(runs(label, width.saturating_sub(2), |i, _| {
            if matched.contains(&i) {
                base.patch(st.matched)
            } else if !selected && muted.contains(&i) {
                st.muted
            } else {
                base
            }
        }));
        Line::from(spans)
    }

    fn refilter(&mut self) {
        self.sel = 0;
        match self.kind {
            Kind::Files | Kind::Symbols | Kind::Project | Kind::Definitions | Kind::Run => {
                if self.query.is_empty() {
                    self.found = self.all.len();
                    self.items = self.all.iter().take(SHOWN).cloned().collect();
                } else {
                    let matches = search::files(&self.paths, &self.query);
                    self.found = matches.len();
                    self.items = matches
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
        let drag = self.drag_tick();
        drag || git || disk || found || def || comp || replace || output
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
        let h = (a.height * 3 / 4).max(a.height.min(7)).min(a.height);
        let r = Rect::new(a.x + (a.width - w) / 2, a.y + (a.height - h) / 2, w, h);
        let enter = if p.kind == Kind::Run { "run" } else { "open" };
        let hints = format!("↑↓ select  Enter {enter}  Esc close");
        let r = popup(f, &st, r, &p.title(), &hints);
        if r.width == 0 || r.height == 0 {
            return;
        }
        let line = |y| Rect::new(r.x, y, r.width, 1);
        let query = Line::from(vec![
            Span::styled("> ", st.accent),
            Span::styled(p.query.clone(), st.bold),
        ]);
        let qw = query.width();
        f.render_widget(Paragraph::new(query), line(r.y));
        let note = if p.indexing() { "indexing…  " } else { "" };
        let note = Line::styled(format!("{note}{}", p.count()), st.muted);
        if qw + 1 + note.width() <= r.width as usize {
            f.render_widget(Paragraph::new(note.right_aligned()), line(r.y));
        }
        let cursor = r.x + (qw as u16).min(r.width - 1);
        f.set_cursor_position(Position::new(cursor, r.y));
        if r.height < 3 {
            return;
        }
        let rule = Span::styled("─".repeat(r.width as usize), st.sep);
        f.render_widget(Paragraph::new(rule), line(r.y + 1));
        let body = Rect::new(r.x, r.y + 2, r.width, r.height - 2);
        let rows = body.height as usize;
        let start = p.sel.saturating_sub(rows.saturating_sub(1));
        let preview = wide && p.kind != Kind::Run;
        let lw = if preview { r.width * 2 / 5 } else { r.width };
        let list_w = if preview { lw.saturating_sub(1) } else { lw };
        let lines: Vec<Line> = p
            .items
            .iter()
            .enumerate()
            .skip(start)
            .take(rows)
            .map(|(i, it)| p.row(it, i == p.sel, list_w as usize, &st))
            .collect();
        f.render_widget(
            Paragraph::new(lines),
            Rect::new(body.x, body.y, list_w, body.height),
        );
        // The selection runs over the whole list width.
        if p.sel < p.items.len() && p.sel - start < rows {
            let y = body.y + (p.sel - start) as u16;
            let row = Rect::new(body.x, y, list_w, 1);
            let buf = f.buffer_mut();
            for x in row.left()..row.right() {
                let cell = &mut buf[(x, y)];
                if cell.symbol() == " " {
                    cell.set_style(st.sel);
                }
            }
        }
        if !preview {
            return;
        }
        let edge = vec![Line::styled("│", st.sep); rows];
        f.render_widget(
            Paragraph::new(edge),
            Rect::new(body.x + lw, body.y, 1, body.height),
        );
        let Some(it) = p.items.get(p.sel) else {
            return;
        };
        let pr = Rect::new(body.x + lw + 1, body.y, body.width - lw - 1, body.height);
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
        let from = first.saturating_sub(LOOK_BACK);
        let take = first - from + rows;
        let (head, window): (&str, Vec<&str>) = match open {
            Some(b) => {
                let buf = b.editor.buffer();
                let end = buf.line_count().min(from + take);
                (buf.line(0), (from..end).map(|i| buf.line(i)).collect())
            }
            None => (
                text.lines().next().unwrap_or(""),
                text.lines().skip(from).take(take).collect(),
            ),
        };
        let lang = Lang::from_path(&it.path).or_else(|| Lang::from_first_line(head));
        let width = (pr.width as usize).saturating_sub(6);
        let mut state = hl::State::default();
        let mut lines = Vec::with_capacity(rows);
        for (i, l) in window.iter().enumerate() {
            let toks = lang.map_or_else(Vec::new, |g| hl::line_capped(g, &mut state, l));
            let n = from + i;
            if n < first {
                continue;
            }
            let mut spans = vec![Span::styled(format!("{:>5} ", n + 1), st.line_nr)];
            spans.extend(runs(l, width, |_, at| {
                // Spans are sorted: the first one not yet passed.
                let next = toks.get(toks.partition_point(|t| t.end <= at));
                let tok = next.filter(|t| t.start <= at);
                st.tok(tok.map_or(Tok::Plain, |t| t.tok))
            }));
            lines.push(Line::from(spans));
        }
        f.render_widget(Paragraph::new(lines), pr);
        if let Some(y) = hit.and_then(|l| l.checked_sub(first)).filter(|&y| y < rows) {
            mark_line(f, Rect::new(pr.x, pr.y + y as u16, pr.width, 1), &st);
        }
    }
}

/// Selection background under a line that keeps its token colours.
fn mark_line(f: &mut Frame, r: Rect, st: &Styles) {
    let mark = match st.sel.bg {
        Some(bg) => Style::new().bg(bg),
        None => Style::new().add_modifier(Modifier::REVERSED),
    };
    let buf = f.buffer_mut();
    buf.set_style(r, mark);
    // 16 colours: a dim token may have the selection's own colour.
    for x in r.left()..r.right() {
        let cell = &mut buf[(x, r.y)];
        if st.sel.bg == Some(cell.fg) {
            cell.fg = st.sel.fg.unwrap_or_default();
        }
    }
}
