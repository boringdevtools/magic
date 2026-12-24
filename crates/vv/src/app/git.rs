//! Git state: status and `HEAD` texts read on threads (drained by `tick`), tree marks,
//! status-line text, gutter signs and the hunk chords (`]c [c`, `Space h/u/B/c`).
//! Outside a repo (or without git) everything stays empty.

use super::linediff::{Hunk, diff};
use super::picker::clip;
use super::popup::popup;
use super::{App, Buf, Overlay};
use crate::changes::git::Git;
use crate::changes::repo::{Blame, Kind, Repo, Res, Status};
use palette_edit::{Buffer, Cmd, MAX_TEXT, Motion};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

/// Idle time after which the status is read again (terminal focused).
const POLL_MS: u64 = 2000;

/// What one status run found: the canonical repo root and its status.
type Found = Option<(PathBuf, Status)>;

pub(crate) struct GitState {
    dir: PathBuf,
    repo: Option<PathBuf>,
    status: Option<Status>,
    /// Absolute path -> tree letter.
    marks: HashMap<PathBuf, char>,
    /// Directories with changes below.
    dirty_dirs: HashSet<PathBuf>,
    status_rx: Option<Receiver<Found>>,
    /// Asked again while a run was in flight.
    again: bool,
    /// Clock time of the last finished run (`None` = stamp on the next tick).
    done_at: Option<u64>,
    pub(super) focused: bool,
    head_rx: Option<Receiver<Head>>,
    /// Numbers the fetched texts.
    seq: u64,
    /// Buffer waiting for its `HEAD` text to jump to the first hunk.
    jump: Option<PathBuf>,
    blame_rx: Option<(Receiver<Res<Blame>>, At)>,
    /// Blame text for the bottom bar, until the next key.
    pub(crate) blame: String,
}

/// The buffer line a blame was asked for.
#[derive(PartialEq, Eq)]
struct At {
    path: PathBuf,
    line: usize,
    rev: u64,
}

/// Rows of the `Space h` popup: `-` old lines, `+` new ones.
#[derive(Debug, Clone)]
pub struct Peek {
    title: String,
    lines: Vec<(char, String)>,
}

/// A finished `HEAD:src` read for the buffer at `path`.
struct Head {
    path: PathBuf,
    src: String,
    oid: Option<String>,
    text: Option<String>,
}

/// Per-buffer diff cache.
#[derive(Default)]
pub(crate) struct BufGit {
    head: Option<HeadText>,
    /// (buffer rev, text number, diffed against nothing) of `hunks`.
    key: Option<(u64, u64, bool)>,
    hunks: Vec<Hunk>,
}

struct HeadText {
    src: String,
    oid: Option<String>,
    seq: u64,
    lines: Option<Vec<String>>,
    /// Too large to diff.
    skip: bool,
}

fn run_status(dir: &Path, repo: Option<PathBuf>) -> Found {
    let git = match repo {
        Some(root) => Git { root },
        None => {
            let g = Git::open(dir).ok()?;
            Git {
                root: g.root.canonicalize().ok()?,
            }
        }
    };
    let status = git.status().ok()?;
    Some((git.root, status))
}

fn letter(k: &Kind) -> char {
    match k {
        Kind::Modified | Kind::TypeChange => 'M',
        Kind::Added => 'A',
        Kind::Deleted => 'D',
        Kind::Renamed { .. } => 'R',
        Kind::Untracked => '?',
        Kind::Conflicted => '!',
    }
}

/// `path` relative to the repo, `/`-separated.
fn rel(repo: &Path, path: &Path) -> Option<String> {
    path.strip_prefix(repo).ok()?.to_str().map(str::to_string)
}

impl GitState {
    pub(crate) fn new(dir: &Path) -> GitState {
        let mut g = GitState {
            dir: dir.to_path_buf(),
            repo: None,
            status: None,
            marks: HashMap::new(),
            dirty_dirs: HashSet::new(),
            status_rx: None,
            again: false,
            done_at: None,
            focused: true,
            head_rx: None,
            seq: 0,
            jump: None,
            blame_rx: None,
            blame: String::new(),
        };
        g.refresh();
        g
    }

    /// Read the status on a thread; while one runs, run once more after it.
    pub(crate) fn refresh(&mut self) {
        if self.status_rx.is_some() {
            self.again = true;
            return;
        }
        let (tx, rx) = channel();
        let (dir, repo) = (self.dir.clone(), self.repo.clone());
        std::thread::spawn(move || {
            let _ = tx.send(run_status(&dir, repo));
        });
        self.status_rx = Some(rx);
    }

    /// True when the status changed.
    fn drain_status(&mut self) -> bool {
        let Some(rx) = &self.status_rx else {
            return false;
        };
        let found = match rx.try_recv() {
            Ok(f) => f,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => None,
        };
        self.status_rx = None;
        self.done_at = None;
        let (repo, status) = found.unzip();
        let changed = status != self.status || repo != self.repo;
        if changed {
            self.repo = repo;
            self.status = status;
            self.index();
        }
        if std::mem::take(&mut self.again) {
            self.refresh();
        }
        changed
    }

    /// Rebuild `marks` and `dirty_dirs` from the status.
    fn index(&mut self) {
        self.marks.clear();
        self.dirty_dirs.clear();
        let (Some(repo), Some(st)) = (&self.repo, &self.status) else {
            return;
        };
        for c in &st.changes {
            let path = repo.join(c.path.trim_end_matches('/'));
            let from = match &c.kind {
                Kind::Renamed { from } => Some(repo.join(from)),
                _ => None,
            };
            for p in from.iter().chain([&path]) {
                for dir in p.ancestors().skip(1).take_while(|d| d != repo) {
                    self.dirty_dirs.insert(dir.to_path_buf());
                }
            }
            // Tracked entries come first: a later `?` for the same path does not win.
            self.marks.entry(path).or_insert_with(|| letter(&c.kind));
        }
    }

    /// The `HEAD` path to diff `path` against (a rename's origin).
    fn source(&self, path: &Path) -> Option<String> {
        let repo = self.repo.as_deref()?;
        let own = rel(repo, path)?;
        let renamed = self
            .status
            .as_ref()?
            .changes
            .iter()
            .find_map(|c| match &c.kind {
                Kind::Renamed { from } if c.path == own => Some(from.clone()),
                _ => None,
            });
        Some(renamed.unwrap_or(own))
    }

    /// A key or paste: a pending jump is off, a shown blame goes.
    pub(crate) fn on_input(&mut self) {
        self.jump = None;
        self.blame.clear();
    }

    /// `b`'s `HEAD` text, once it is the one for its current path and the current commit.
    fn head<'a>(&self, b: &'a Buf) -> Option<&'a HeadText> {
        let src = self.source(&b.path)?;
        let oid = &self.status.as_ref()?.oid;
        b.git
            .head
            .as_ref()
            .filter(|h| h.src == src && h.oid == *oid)
    }

    /// Source of the text `b` still lacks; `None` when its cache is current.
    fn wanted(&self, b: &Buf) -> Option<String> {
        if b.read_only {
            return None;
        }
        let src = self.source(&b.path)?;
        self.head(b).is_none().then_some(src)
    }

    fn fetch(&mut self, b: &Buf) {
        if self.head_rx.is_some() {
            return;
        }
        let (Some(src), Some(root)) = (self.wanted(b), self.repo.clone()) else {
            return;
        };
        let oid = self.status.as_ref().and_then(|s| s.oid.clone());
        let path = b.path.clone();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let text = Git { root }.head_text(&src).ok().flatten();
            let _ = tx.send(Head {
                path,
                src,
                oid,
                text,
            });
        });
        self.head_rx = Some(rx);
    }

    fn drain_head(&mut self, bufs: &mut [Buf]) -> bool {
        let Some(rx) = &self.head_rx else {
            return false;
        };
        let head = match rx.try_recv() {
            Ok(h) => h,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => {
                self.head_rx = None;
                return false;
            }
        };
        self.head_rx = None;
        let Some(b) = bufs.iter_mut().find(|b| b.path == head.path) else {
            return false;
        };
        self.seq += 1;
        let skip = head.text.as_ref().is_some_and(|t| t.len() > MAX_TEXT);
        b.git.head = Some(HeadText {
            src: head.src,
            oid: head.oid,
            seq: self.seq,
            lines: head
                .text
                .filter(|_| !skip)
                .map(|t| Buffer::from_text(&t).lines().to_vec()),
            skip,
        });
        true
    }

    /// Recompute `b`'s hunks if its text, `HEAD` text or kind of change moved.
    fn sync(&self, b: &mut Buf) {
        let rev = b.editor.rev();
        let Some(head) = b
            .git
            .head
            .as_ref()
            .filter(|h| !h.skip && self.repo.is_some())
        else {
            b.git.hunks.clear();
            b.git.key = None;
            return;
        };
        // Not in HEAD: all added if git lists it as new, nothing if ignored.
        let new = head.lines.is_none() && matches!(self.marks.get(&b.path), Some('?' | 'A'));
        let key = (rev, head.seq, new);
        if b.git.key == Some(key) {
            return;
        }
        let lines = b.editor.buffer().lines();
        b.git.hunks = match &head.lines {
            Some(old) => diff(old, lines),
            None if new => {
                // The empty "line" after a final newline is not one.
                let n = lines.len() - usize::from(lines.last().is_some_and(String::is_empty));
                diff(&[], &lines[..n])
            }
            None => Vec::new(),
        };
        b.git.key = Some(key);
    }
}

impl Buf {
    pub(super) fn git_hunks(&self) -> &[Hunk] {
        &self.git.hunks
    }
}

/// The line a hunk is reached at, `last` being the last line a cursor can sit on.
fn anchor(h: &Hunk, last: usize) -> usize {
    h.new_start.min(last)
}

/// Index of the hunk at `line`: covering it, else (on the last line) one past the end.
fn hunk_at(hunks: &[Hunk], line: usize, last: usize) -> Option<usize> {
    hunks
        .iter()
        .position(|h| (h.new_start..h.new_start + h.new_len.max(1)).contains(&line))
        .or_else(|| {
            (line == last)
                .then(|| hunks.iter().position(|h| h.new_start > last))
                .flatten()
        })
}

fn age(secs: u64) -> String {
    const DAY: u64 = 86_400;
    let (n, unit) = match secs {
        0..60 => (secs, "s"),
        60..3600 => (secs / 60, "m"),
        3600..DAY => (secs / 3600, "h"),
        _ if secs < 30 * DAY => (secs / DAY, "d"),
        _ if secs < 365 * DAY => (secs / (30 * DAY), "mo"),
        _ => (secs / (365 * DAY), "y"),
    };
    format!("{n}{unit} ago")
}

/// File text as one popup row: no control characters reach the terminal.
fn printable(s: &str) -> String {
    s.replace('\t', "    ")
        .chars()
        .filter(|c| !c.is_control())
        .collect()
}

/// Popup rows kept; more than any screen shows.
const PEEK_MAX: usize = 500;

/// Gutter sign of line `line` of `n`.
pub(super) fn sign(hunks: &[Hunk], line: usize, n: usize) -> Option<char> {
    let i = hunks.partition_point(|h| h.new_start + h.new_len.max(1) <= line);
    if let Some(h) = hunks.get(i).filter(|h| h.new_start <= line) {
        return Some(match (h.old_len, h.new_len) {
            (0, _) => '+',
            (_, 0) => '_',
            _ => '~',
        });
    }
    // Removed after the last line: mark that line.
    let tail = hunks
        .last()
        .is_some_and(|h| h.new_len == 0 && h.new_start >= n);
    (tail && line + 1 == n).then_some('_')
}

impl App {
    /// Drain the git threads and start what is due; true when something changed.
    pub(super) fn git_tick(&mut self) -> bool {
        let now = self.now();
        let g = &mut self.git;
        let mut changed = g.drain_status();
        changed |= g.drain_head(&mut self.bufs);
        if g.status_rx.is_none() && g.repo.is_some() {
            let since = *g.done_at.get_or_insert(now);
            if g.focused && now.saturating_sub(since) >= POLL_MS {
                g.refresh();
            }
        }
        if let Some(b) = self.bufs.get_mut(self.cur) {
            g.fetch(b);
            g.sync(b);
        }
        changed |= self.drain_blame();
        changed |= self.apply_jump();
        changed |= self.panel_tick();
        changed
    }

    /// True while a status or `HEAD` read, or a job of the changes panel, is pending.
    pub fn git_busy(&self) -> bool {
        self.git.status_rx.is_some()
            || self.git.head_rx.is_some()
            || self.git.blame_rx.is_some()
            || self.panel_busy()
    }

    /// Terminal focus: polling stops while unfocused; regaining it reads at once.
    pub fn set_terminal_focus(&mut self, on: bool) {
        self.git.focused = on;
        if on {
            self.git.refresh();
        } else {
            self.drag_end();
        }
    }

    /// Changes of the current buffer against `HEAD`, in line order.
    pub fn hunks(&mut self) -> &[Hunk] {
        match self.bufs.get_mut(self.cur) {
            Some(b) => {
                self.git.sync(b);
                &b.git.hunks
            }
            None => &[],
        }
    }

    /// The `HEAD` lines the hunks' `old_start`/`old_len` index into.
    pub fn head_lines(&self) -> Option<&[String]> {
        self.current()?.git.head.as_ref()?.lines.as_deref()
    }

    /// Tree letter (or dot on a directory) of `path`, with its colour.
    pub(super) fn git_mark(&self, path: &Path, is_dir: bool) -> Option<(char, Style)> {
        let st = &self.styles;
        if let Some(&c) = self.git.marks.get(path) {
            let style = match c {
                'A' => st.ok,
                'D' | '!' => st.danger,
                'R' => st.accent,
                '?' => st.muted,
                _ => st.warn,
            };
            return Some((c, style));
        }
        (is_dir && self.git.dirty_dirs.contains(path)).then_some(('•', st.warn))
    }

    /// `branch ↑n ↓n ~n` for the status line; empty outside a repo.
    pub(super) fn git_label(&self) -> String {
        let Some(st) = &self.git.status else {
            return String::new();
        };
        let mut s = match (&st.branch, &st.oid) {
            (Some(b), _) => b.clone(),
            (None, Some(o)) => o.chars().take(7).collect(),
            (None, None) => String::new(),
        };
        for (mark, n) in [
            ('↑', st.ahead as usize),
            ('↓', st.behind as usize),
            ('~', st.changes.len()),
        ] {
            if n > 0 {
                s.push_str(&format!(" {mark}{n}"));
            }
        }
        s
    }

    /// The current buffer's hunks against a loaded `HEAD` file, with the cursor line and the
    /// last line; `None` (and a message) when there is nothing to work on.
    fn ready_hunks(&mut self) -> Option<(Vec<Hunk>, usize, usize)> {
        let b = self.bufs.get(self.cur)?;
        if b.read_only {
            self.msg = "read-only buffer".into();
            return None;
        }
        let problem = match (&self.git.repo, self.git.head(b)) {
            (None, _) if self.git.status_rx.is_none() => Some("not a git repository"),
            (_, None) => Some("git: HEAD not loaded yet"),
            (_, Some(h)) if h.skip => Some("git: HEAD text too large"),
            _ => None,
        };
        if let Some(p) = problem {
            self.msg = p.into();
            return None;
        }
        let hunks = self.hunks().to_vec();
        Some((hunks, self.cur_pos().0, self.last_line()))
    }

    /// `]c` (`fwd`) / `[c`: the next or previous hunk, wrapping.
    pub(super) fn hunk_jump(&mut self, fwd: bool) {
        let Some((hunks, line, last)) = self.ready_hunks() else {
            return;
        };
        if hunks.is_empty() {
            self.msg = "no changes".into();
            return;
        }
        let i = if fwd {
            hunks
                .iter()
                .position(|h| anchor(h, last) > line)
                .unwrap_or(0)
        } else {
            hunks
                .iter()
                .rposition(|h| anchor(h, last) < line)
                .unwrap_or(hunks.len() - 1)
        };
        self.goto(anchor(&hunks[i], last), 0);
        self.msg = format!("{}/{}", i + 1, hunks.len());
    }

    /// The hunk under the cursor and the `HEAD` lines it replaced.
    fn hunk_here(&mut self) -> Option<(Hunk, Vec<String>, String)> {
        let (hunks, line, last) = self.ready_hunks()?;
        let Some(i) = hunk_at(&hunks, line, last) else {
            self.msg = "no change at cursor".into();
            return None;
        };
        let h = hunks[i];
        let Some(head) = self.head_lines() else {
            self.msg = "not in HEAD".into();
            return None;
        };
        let old = head[h.old_start..h.old_start + h.old_len].to_vec();
        Some((h, old, format!("hunk {}/{}", i + 1, hunks.len())))
    }

    /// `Space h`.
    pub(super) fn peek_hunk(&mut self) {
        let Some((h, old, title)) = self.hunk_here() else {
            return;
        };
        let Some(b) = self.current() else { return };
        let new = b.editor.buffer().lines();
        let new = &new[h.new_start..h.new_start + h.new_len];
        let lines = old
            .iter()
            .map(|l| ('-', l))
            .chain(new.iter().map(|l| ('+', l)))
            .take(PEEK_MAX)
            .map(|(s, l)| (s, printable(l)))
            .collect();
        self.overlay = Some(Overlay::Peek(Peek { title, lines }));
    }

    pub(super) fn draw_peek(&self, f: &mut Frame) {
        let Some(Overlay::Peek(p)) = &self.overlay else {
            return;
        };
        let a = f.area();
        let hints = "any key closes";
        let width = |s: &str| Span::raw(s).width();
        let widest = p.lines.iter().map(|l| width(&clip(&l.1, 500)) + 1).max();
        let w = widest
            .unwrap_or(0)
            .max(width(&p.title) + 2)
            .max(width(hints) + 2);
        // Two border and two padding cells.
        let w = (w + 4).min(a.width as usize) as u16;
        let h = (p.lines.len() + 2).min(a.height as usize) as u16;
        let r = Rect::new(a.x + (a.width - w) / 2, a.y + (a.height - h) / 2, w, h);
        let st = self.styles;
        let inner = popup(f, &st, r, &p.title, hints);
        let room = inner.height as usize;
        let shown = if p.lines.len() > room {
            room.saturating_sub(1)
        } else {
            room
        };
        for (i, (sign, t)) in p.lines.iter().take(shown).enumerate() {
            let (mark, bg) = if *sign == '-' {
                (st.danger, st.del_bg)
            } else {
                (st.ok, st.add_bg)
            };
            // Without tints (16 colours, NO_COLOR) the whole line carries the sign's colour.
            let text = if bg.bg.is_some() { st.fg } else { mark };
            let line = Line::from(vec![
                Span::styled(sign.to_string(), mark),
                Span::styled(clip(t, (inner.width as usize).saturating_sub(1)), text),
            ]);
            let y = inner.y + i as u16;
            f.render_widget(Paragraph::new(line), Rect::new(inner.x, y, inner.width, 1));
            // The tint runs from border to border.
            let row = Rect::new(r.x + 1, y, r.width.saturating_sub(2), 1);
            super::style::tint(f.buffer_mut(), row, bg);
        }
        if p.lines.len() > shown && shown < room {
            let more = format!("… {} more", p.lines.len() - shown);
            let y = inner.y + shown as u16;
            f.render_widget(
                Paragraph::new(Span::styled(more, st.muted)),
                Rect::new(inner.x, y, inner.width, 1),
            );
        }
    }

    /// `Space u`: put the `HEAD` lines back as one undoable edit (not saved).
    pub(super) fn revert_hunk(&mut self) {
        if !self.writable() {
            return;
        }
        let Some((h, old, _)) = self.hunk_here() else {
            return;
        };
        let Some(b) = self.current() else { return };
        // `head_text` decodes lossily: such a line would not come back as it was.
        if old.iter().any(|l| l.contains('\u{fffd}')) {
            self.msg = "HEAD text is not UTF-8".into();
            return;
        }
        let (n, rev) = (b.editor.buffer().line_count(), b.editor.rev());
        let end = h.new_start + h.new_len;
        // Select the hunk's lines with one line end: the one after them, or (at the end of
        // the buffer) the one before.
        let text = if end < n {
            self.goto(h.new_start, 0);
            for _ in 0..h.new_len {
                self.ed(Cmd::Move(Motion::Down, true));
            }
            old.iter().map(|l| format!("{l}\n")).collect()
        } else {
            let text = if h.new_start > 0 {
                let len = self.llen(h.new_start - 1);
                self.goto(h.new_start - 1, len);
                old.iter().map(|l| format!("\n{l}")).collect()
            } else {
                self.goto(0, 0);
                old.join("\n")
            };
            self.ed(Cmd::Move(Motion::DocEnd, true));
            text
        };
        if !text.is_empty() {
            self.ed(Cmd::Insert(text));
        } else if self.current().is_some_and(|b| !b.editor.sel().is_empty()) {
            self.ed(Cmd::Cut);
        }
        if self.current().is_some_and(|b| b.editor.rev() == rev) {
            self.msg = "cannot revert: too large".into();
        }
        let line = h.new_start.min(self.last_line());
        self.goto(line, 0);
    }

    fn at(&self) -> Option<At> {
        let b = self.current()?;
        Some(At {
            path: b.path.clone(),
            line: b.editor.cursor_chars().0,
            rev: b.editor.rev(),
        })
    }

    /// `Space B`: blame the cursor line of the buffer text on a thread.
    pub(super) fn blame_line(&mut self) {
        let Some(at) = self.at() else { return };
        let Some(b) = self.bufs.get(self.cur) else {
            return;
        };
        if b.read_only {
            self.msg = "read-only buffer".into();
            return;
        }
        let (Some(root), Some(src)) = (self.git.repo.clone(), self.git.source(&b.path)) else {
            self.msg = "not a git repository".into();
            return;
        };
        if self
            .git
            .head(b)
            .is_some_and(|h| h.lines.is_none() && !h.skip)
        {
            self.git.blame = "not committed yet".into();
            return;
        }
        let contents = b.editor.buffer().text_for_save();
        let line = at.line + 1;
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(Git { root }.blame(&src, line, &contents));
        });
        self.git.blame_rx = Some((rx, at));
    }

    fn drain_blame(&mut self) -> bool {
        let Some((rx, _)) = &self.git.blame_rx else {
            return false;
        };
        let found = match rx.try_recv() {
            Ok(f) => f,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Err("git blame failed".into()),
        };
        let asked = self.git.blame_rx.take().map(|(_, at)| at);
        if asked != self.at() {
            return false;
        }
        self.git.blame = match found {
            Ok(b) if b.committed => {
                printable(&format!("{}, {}, {}", b.author, age(b.age_secs), b.subject))
            }
            Ok(_) => "not committed yet".into(),
            Err(e) => printable(&e),
        };
        true
    }

    /// The repo root; `None` and a message while unknown or outside a repo.
    pub(super) fn repo_root(&mut self) -> Option<PathBuf> {
        if self.git.repo.is_none() {
            self.msg = if self.git_loading() {
                "git: status not loaded yet".into()
            } else {
                "not a git repository".into()
            };
        }
        self.git.repo.clone()
    }

    /// True until the first status run has answered.
    pub(super) fn git_loading(&self) -> bool {
        self.git.status.is_none() && self.git.status_rx.is_some()
    }

    /// Changed files as `(tree letter, path)`; `None` outside a repo.
    pub(super) fn changed_files(&self) -> Option<Vec<(char, PathBuf)>> {
        let (repo, st) = (self.git.repo.as_ref()?, self.git.status.as_ref()?);
        let mut seen = HashSet::new();
        Some(
            st.changes
                .iter()
                .map(|c| repo.join(c.path.trim_end_matches('/')))
                .filter(|p| seen.insert(p.clone()))
                .filter_map(|p| Some((*self.git.marks.get(&p)?, p)))
                .collect(),
        )
    }

    /// Put the cursor on the current buffer's first hunk, now or once its `HEAD` text is
    /// here; a key or paste before that cancels it. Call after `open_file`.
    pub(super) fn jump_to_first_hunk(&mut self) {
        self.git.jump = self.current().map(|b| b.path.clone());
        self.apply_jump();
    }

    fn apply_jump(&mut self) -> bool {
        let Some(path) = &self.git.jump else {
            return false;
        };
        let Some(b) = self
            .bufs
            .get(self.cur)
            .filter(|b| b.path == *path && !b.read_only)
        else {
            self.git.jump = None;
            return false;
        };
        if self.git.head(b).is_none() {
            return false;
        }
        self.git.jump = None;
        let Some(first) = self.hunks().first().copied() else {
            return false;
        };
        let line = first.new_start.min(self.last_line());
        self.goto(line, 0);
        true
    }
}
