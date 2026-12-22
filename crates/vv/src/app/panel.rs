//! `Space g`: the `cg` changes panel. One worker thread owns the `changes::app::App` and
//! its `Git`; the UI sends it one job at a time and draws the last copy it sent back, so git
//! never blocks. Keys that arrive while a slow job runs are dropped, never applied later
//! (type-ahead could confirm a discard).

use super::buf::stamp;
use super::{App, Buf, Focus};
use crate::changes::app::{App as Changes, Mode};
use crate::changes::git::{Git, batch_ssh_on_this_thread};
use crate::changes::repo::Status;
use crate::changes::view;
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::text::Span;
use ratatui::widgets::{Clear, Paragraph};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::{Duration, Instant};

/// A job this long is "slow": it shows "working…" and drops what was typed meanwhile.
const SLOW: Duration = Duration::from_millis(300);
/// Idle time before the status is read again, as in `cg`.
const IDLE_MS: u64 = 2000;

enum Job {
    /// The panel was (re)opened.
    Open,
    Refresh,
    Key(KeyEvent),
    /// Text for the commit message.
    Paste(String),
}

struct Done {
    view: Box<Changes>,
    took: Duration,
}

struct InFlight {
    since: Instant,
    /// Which opening of the panel asked; a late `q` or edit must not hit a newer one.
    opening: u64,
    refresh: bool,
    /// Git may be writing files, the index or refs.
    mutating: bool,
}

pub(crate) struct Panel {
    root: PathBuf,
    jobs: Sender<Job>,
    done: Receiver<Done>,
    view: Box<Changes>,
    open: bool,
    opening: u64,
    /// `Job::Open` still to be sent (the worker was busy).
    reopen: bool,
    queue: VecDeque<Job>,
    busy: Option<InFlight>,
    /// Clock time of the last answer.
    idle_since: u64,
    /// What happened to open buffers, shown once the panel closes.
    notes: Vec<String>,
}

fn work(git: Git, jobs: Receiver<Job>, done: Sender<Done>) {
    batch_ssh_on_this_thread(&git.root);
    let mut app = Changes::new();
    for job in jobs {
        let t0 = Instant::now();
        match job {
            Job::Open => {
                if matches!(app.mode, Mode::Confirm(_) | Mode::Commit(_)) {
                    app.mode = Mode::Normal;
                }
                app.msg.clear();
                app.refresh(&git);
            }
            Job::Refresh => {
                app.refresh(&git);
            }
            Job::Key(k) => app.key(k, &git),
            Job::Paste(t) => {
                if let Mode::Commit(s) = &mut app.mode {
                    s.push_str(&t);
                }
            }
        }
        let view = Box::new(app.clone());
        // Both are one-shot requests to the UI.
        app.quit = false;
        app.need_editor = None;
        let took = t0.elapsed();
        if done.send(Done { view, took }).is_err() {
            return;
        }
    }
}

impl Panel {
    fn start(root: PathBuf) -> Panel {
        let (jobs, job_rx) = channel();
        let (done_tx, done) = channel();
        let git = Git { root: root.clone() };
        std::thread::spawn(move || work(git, job_rx, done_tx));
        Panel {
            root,
            jobs,
            done,
            view: Box::new(Changes::new()),
            open: false,
            opening: 0,
            reopen: false,
            queue: VecDeque::new(),
            busy: None,
            idle_since: 0,
            notes: Vec::new(),
        }
    }

    fn slow(&self) -> bool {
        self.busy.as_ref().is_some_and(|b| b.since.elapsed() > SLOW)
    }

    /// Send the next job, if the worker is free.
    fn pump(&mut self) {
        if self.busy.is_some() {
            return;
        }
        let job = if std::mem::take(&mut self.reopen) {
            Job::Open
        } else {
            match self.queue.pop_front() {
                Some(j) => j,
                None => return,
            }
        };
        let refresh = matches!(job, Job::Open | Job::Refresh);
        let mutating = matches!(&job, Job::Key(k) if self.view.mutates(*k));
        if self.jobs.send(job).is_ok() {
            self.busy = Some(InFlight {
                since: Instant::now(),
                opening: self.opening,
                refresh,
                mutating,
            });
        }
    }

    fn push(&mut self, job: Job) {
        if !self.slow() {
            self.queue.push_back(job);
            self.pump();
        }
    }
}

impl App {
    pub(super) fn panel_shown(&self) -> bool {
        self.panel.as_ref().is_some_and(|p| p.open)
    }

    /// True while a job of the panel's worker is running.
    pub(super) fn panel_busy(&self) -> bool {
        self.panel.as_ref().is_some_and(|p| p.busy.is_some())
    }

    /// True while the running job may be writing.
    pub(super) fn git_mutating(&self) -> bool {
        let busy = self.panel.as_ref().and_then(|p| p.busy.as_ref());
        busy.is_some_and(|b| b.mutating)
    }

    /// Block until a writing git job ends (exiting would cut its pipes half way);
    /// `notice` runs first if there is anything to wait for.
    pub fn wait_git(&mut self, notice: impl FnOnce()) {
        if !self.git_mutating() {
            return;
        }
        notice();
        while self.git_mutating() {
            std::thread::sleep(Duration::from_millis(20));
            self.panel_tick();
        }
    }

    /// `Space g`.
    pub(super) fn open_panel(&mut self) {
        if self.panel.is_none() {
            let Some(root) = self.repo_root() else {
                return;
            };
            self.panel = Some(Panel::start(root));
        }
        let Some(p) = &mut self.panel else { return };
        p.open = true;
        p.opening += 1;
        p.reopen = true;
        p.pump();
    }

    fn close_panel(&mut self) {
        let Some(p) = &mut self.panel else { return };
        p.open = false;
        p.reopen = false;
        p.queue.clear();
        // A running job may be half way through the files: its answer reloads.
        if p.busy.is_none() {
            self.sync_disk();
        }
        self.report_disk();
    }

    pub(super) fn panel_key(&mut self, k: KeyEvent) {
        let Some(p) = &mut self.panel else { return };
        if !p.slow() {
            return p.push(Job::Key(k));
        }
        let ctrl_c = k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl_c || matches!(k.code, KeyCode::Esc | KeyCode::Char('q')) {
            self.close_panel();
        }
    }

    pub(super) fn panel_paste(&mut self, text: &str) {
        if let Some(p) = &mut self.panel {
            p.push(Job::Paste(text.to_string()));
        }
    }

    /// Take the worker's answer and start what is due; true when something changed.
    pub(super) fn panel_tick(&mut self) -> bool {
        let now = self.now();
        let focused = self.git.focused;
        let Some(p) = &mut self.panel else {
            return false;
        };
        let done = match p.done.try_recv() {
            Ok(d) => d,
            Err(TryRecvError::Empty) => {
                let calm = matches!(p.view.mode, Mode::Normal | Mode::Conflict);
                if p.open
                    && focused
                    && calm
                    && p.busy.is_none()
                    && now.saturating_sub(p.idle_since) >= IDLE_MS
                {
                    p.queue.push_back(Job::Refresh);
                    p.pump();
                }
                // "working…" appears without any input.
                return p.open && p.slow();
            }
            Err(TryRecvError::Disconnected) => {
                self.panel = None;
                self.msg = "git worker stopped".into();
                return true;
            }
        };
        let Some(job) = p.busy.take() else {
            return false;
        };
        p.idle_since = now;
        // A refresh that moved the selection: what was typed meant another file.
        let moved = job.refresh
            && p.view.selected().map(|c| &c.path) != done.view.selected().map(|c| &c.path);
        if done.took > SLOW || moved {
            p.queue.clear();
        }
        p.view = done.view;
        let edit = p.view.need_editor.take().map(|f| p.root.join(f));
        let quit = std::mem::take(&mut p.view.quit);
        let current = p.open && job.opening == p.opening;
        // Before the next job starts writing.
        self.sync_disk();
        if let Some(p) = &mut self.panel {
            p.pump();
        }
        if current && (quit || edit.is_some()) {
            self.close_panel();
            if let Some(path) = edit {
                self.edit_from_panel(&path);
            }
        } else if !self.panel_shown() {
            self.report_disk();
        }
        true
    }

    fn edit_from_panel(&mut self, path: &std::path::Path) {
        self.open_file(path);
        let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        if self.current().is_some_and(|b| b.path == path) {
            self.focus = Focus::Editor;
            self.jump_to_first_hunk();
        }
    }

    /// Git may have rewritten files: reload clean buffers, note the others, refresh.
    fn sync_disk(&mut self) {
        let mut notes = Vec::new();
        for i in 0..self.bufs.len() {
            let b = &mut self.bufs[i];
            let now = stamp(&b.path);
            // A stale buffer whose edits were undone can follow the disk again.
            if now == b.disk && !(b.stale && !b.dirty() && now.is_some()) {
                continue;
            }
            let path = b.path.display().to_string();
            if now.is_none() {
                b.disk = None;
                b.stale = true;
                notes.push(format!("deleted on disk: {path} (buffer kept)"));
            } else if b.dirty() {
                b.disk = now;
                b.stale = true;
                notes.push(format!("changed on disk: {path} (unsaved buffer kept)"));
            } else {
                match Buf::open(&b.path) {
                    Ok((fresh, _)) => self.replace_buf(i, fresh),
                    Err(e) => notes.push(format!("{path}: {e}")),
                }
            }
        }
        self.tree.refresh();
        self.git.refresh();
        if let Some(p) = &mut self.panel {
            p.notes.append(&mut notes);
        }
    }

    /// Put `fresh` in place of buffer `i`, the cursor staying on its line.
    fn replace_buf(&mut self, i: usize, fresh: Buf) {
        let line = self.bufs[i].editor.cursor_chars().0;
        self.bufs[i] = fresh;
        let cur = std::mem::replace(&mut self.cur, i);
        let line = line.min(self.last_line());
        self.goto(line, 0);
        self.cur = cur;
        if i == cur {
            self.reset_modal();
        }
    }

    fn report_disk(&mut self) {
        if let Some(p) = &mut self.panel
            && !p.notes.is_empty()
        {
            self.msg = std::mem::take(&mut p.notes).join("; ");
        }
    }

    pub(super) fn draw_panel(&self, f: &mut Frame) {
        let Some(p) = &self.panel else { return };
        view::draw(f, &p.view, &self.styles);
        // Before the first answer there is nothing to show but the wait.
        let first = p.busy.is_some() && p.view.status == Status::default();
        if p.slow() || first {
            let a = f.area();
            let row = Rect::new(a.x, a.y + a.height.saturating_sub(1), a.width, 1);
            f.render_widget(Clear, row);
            f.render_widget(
                Paragraph::new(Span::styled(" working…", self.styles.muted)),
                row,
            );
        }
    }
}
