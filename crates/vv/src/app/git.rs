//! Git state: status and `HEAD` texts read on threads (drained by `tick`), tree marks,
//! status-line text and gutter signs. Outside a repo (or without git) everything stays empty.

use super::linediff::{Hunk, diff};
use super::{App, Buf};
use crate::changes::git::Git;
use crate::changes::repo::{Kind, Repo, Status};
use palette_edit::{Buffer, MAX_TEXT};
use ratatui::style::Style;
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
    focused: bool,
    head_rx: Option<Receiver<Head>>,
    /// Numbers the fetched texts.
    seq: u64,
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

    /// Source of the text `b` still lacks; `None` when its cache is current.
    fn wanted(&self, b: &Buf) -> Option<String> {
        if b.read_only {
            return None;
        }
        let src = self.source(&b.path)?;
        let oid = &self.status.as_ref()?.oid;
        let current = b
            .git
            .head
            .as_ref()
            .is_some_and(|h| h.src == src && h.oid == *oid);
        (!current).then_some(src)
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
        changed
    }

    /// True while a status or `HEAD` read is pending.
    pub fn git_busy(&self) -> bool {
        self.git.status_rx.is_some() || self.git.head_rx.is_some()
    }

    /// Terminal focus: polling stops while unfocused; regaining it reads at once.
    pub fn set_terminal_focus(&mut self, on: bool) {
        self.git.focused = on;
        if on {
            self.git.refresh();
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
}
