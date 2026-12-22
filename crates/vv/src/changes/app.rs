//! Pure state of the changes TUI. Keys act on a `Repo`; no terminal here.

use super::repo::{Change, Kind, Push, Repo, Res, Side, Status, Sync};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confirm {
    One,
    All,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Confirm(Confirm),
    /// One-line commit message editor.
    Commit(String),
    Conflict,
    /// Commit log overlay.
    Log,
    Help,
}

const PAGE: usize = 10;

#[derive(Clone)]
pub struct App {
    pub status: Status,
    /// Files shown on the left (conflicted paths only in conflict mode).
    pub list: Vec<Change>,
    pub sel: usize,
    pub diff: String,
    pub scroll: usize,
    pub focus: Focus,
    pub mode: Mode,
    pub msg: String,
    pub quit: bool,
    /// Set when the loop must suspend the TUI and run the editor on this path.
    pub need_editor: Option<String>,
    /// Text of the log view.
    pub log: String,
    pub log_scroll: usize,
    /// Mode to return to when the help or log view closes.
    back: Mode,
}

impl App {
    pub fn new() -> Self {
        Self {
            status: Status::default(),
            list: Vec::new(),
            sel: 0,
            diff: String::new(),
            scroll: 0,
            focus: Focus::Left,
            mode: Mode::Normal,
            msg: String::new(),
            quit: false,
            need_editor: None,
            log: String::new(),
            log_scroll: 0,
            back: Mode::Normal,
        }
    }

    pub fn selected(&self) -> Option<&Change> {
        self.list.get(self.sel)
    }

    fn set_err<T>(&mut self, r: Res<T>) -> Option<T> {
        match r {
            Ok(v) => Some(v),
            Err(e) => {
                self.msg = e;
                None
            }
        }
    }

    /// Reload status, keep the selection by path, reload the diff.
    pub fn refresh(&mut self, repo: &dyn Repo) -> bool {
        let prev = self.selected().map(|c| c.path.clone());
        let Some(st) = self.set_err(repo.status()) else {
            return false;
        };
        let conflicted = st.changes.iter().any(|c| c.kind == Kind::Conflicted);
        match self.mode {
            Mode::Conflict if st.op.is_none() && !conflicted => self.mode = Mode::Normal,
            Mode::Normal if st.op.is_some() || conflicted => self.mode = Mode::Conflict,
            _ => {}
        }
        self.list = if self.mode == Mode::Conflict {
            st.changes
                .iter()
                .filter(|c| c.kind == Kind::Conflicted)
                .cloned()
                .collect()
        } else {
            st.changes.clone()
        };
        self.status = st;
        self.sel = prev
            .clone()
            .and_then(|p| self.list.iter().position(|c| c.path == p))
            .unwrap_or(self.sel)
            .min(self.list.len().saturating_sub(1));
        let same = prev_same(&prev, self.selected());
        self.load_diff(repo, !same);
        true
    }

    fn load_diff(&mut self, repo: &dyn Repo, reset: bool) {
        if reset {
            self.scroll = 0;
        }
        self.diff = match self.list.get(self.sel).cloned() {
            None => String::new(),
            Some(c) => match repo.diff(&c) {
                Ok(d) => d,
                Err(e) => {
                    self.msg = e;
                    String::new()
                }
            },
        };
        self.clamp_scroll();
    }

    fn clamp_scroll(&mut self) {
        self.scroll = self
            .scroll
            .min(super::view::shown_lines(&self.diff).saturating_sub(1));
    }

    /// Would this key make git write (worktree, index or refs)?
    pub fn mutates(&self, k: KeyEvent) -> bool {
        match self.mode {
            Mode::Confirm(_) => k.code == KeyCode::Char('y'),
            Mode::Commit(_) => k.code == KeyCode::Enter,
            Mode::Normal | Mode::Conflict => {
                !k.modifiers.contains(KeyModifiers::CONTROL)
                    && matches!(k.code, KeyCode::Char(c) if " sfpmtaCA".contains(c))
            }
            Mode::Log | Mode::Help => false,
        }
    }

    pub fn key(&mut self, k: KeyEvent, repo: &dyn Repo) {
        match self.mode.clone() {
            Mode::Help => self.mode = self.back.clone(),
            Mode::Log => self.log_key(k),
            Mode::Confirm(c) => {
                self.mode = Mode::Normal;
                if k.code == KeyCode::Char('y') {
                    self.discard(c, repo);
                } else {
                    self.msg = "discard cancelled".into();
                }
            }
            Mode::Commit(s) => self.commit_key(k, s, repo),
            Mode::Normal | Mode::Conflict => self.main_key(k, repo),
        }
    }

    fn log_key(&mut self, k: KeyEvent) {
        let last = self.log.lines().count().saturating_sub(1);
        let at = self.log_scroll;
        match k.code {
            KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => self.quit = true,
            KeyCode::Esc | KeyCode::Char('q' | 'l') => self.mode = self.back.clone(),
            KeyCode::Char('j') | KeyCode::Down => self.log_scroll = (at + 1).min(last),
            KeyCode::Char('k') | KeyCode::Up => self.log_scroll = at.saturating_sub(1),
            KeyCode::PageDown => self.log_scroll = (at + PAGE).min(last),
            KeyCode::PageUp => self.log_scroll = at.saturating_sub(PAGE),
            KeyCode::Char('g') => self.log_scroll = 0,
            KeyCode::Char('G') => self.log_scroll = last,
            _ => {}
        }
    }

    fn toggle_stage(&mut self, repo: &dyn Repo) {
        let Some(c) = self.selected().cloned() else {
            return;
        };
        if c.kind == Kind::Conflicted {
            self.msg = "resolve the conflict first".into();
            return;
        }
        // An untracked entry can share its path with a staged deletion.
        let unstage = c.kind != Kind::Untracked
            && self.status.staged.contains(&c.path)
            && !self.status.partial.contains(&c.path);
        let r = if unstage {
            repo.unstage(&c).map(|_| format!("unstaged {}", c.path))
        } else {
            repo.stage(&c).map(|_| format!("staged {}", c.path))
        };
        if let Some(m) = self.set_err(r) {
            self.msg = m;
        }
        self.refresh(repo);
    }

    fn edit_selected(&mut self) {
        match self.selected() {
            Some(c) if c.kind == Kind::Deleted => {
                self.msg = format!("{} is deleted: nothing to edit", c.path);
            }
            Some(c) => self.need_editor = Some(c.path.clone()),
            None => {}
        }
    }

    fn discard(&mut self, c: Confirm, repo: &dyn Repo) {
        let r = match c {
            Confirm::One => match self.selected().cloned() {
                Some(ch) => repo.discard(&ch).map(|_| format!("discarded {}", ch.path)),
                None => return,
            },
            Confirm::All => repo.discard_all().map(|_| "discarded all changes".into()),
        };
        if let Some(m) = self.set_err(r) {
            self.msg = m;
        }
        self.refresh(repo);
    }

    fn commit_key(&mut self, k: KeyEvent, mut s: String, repo: &dyn Repo) {
        match k.code {
            KeyCode::Esc => self.mode = Mode::Normal,
            KeyCode::Backspace => {
                s.pop();
                self.mode = Mode::Commit(s);
            }
            KeyCode::Char(c) if !k.modifiers.contains(KeyModifiers::CONTROL) => {
                s.push(c);
                self.mode = Mode::Commit(s);
            }
            KeyCode::Enter => {
                if s.trim().is_empty() {
                    self.msg = "empty commit message".into();
                    self.mode = Mode::Commit(s);
                    return;
                }
                self.mode = Mode::Normal;
                let r = repo.commit_push(s.trim());
                self.pushed(r, "committed and pushed");
                self.refresh(repo);
            }
            _ => self.mode = Mode::Commit(s),
        }
    }

    fn pushed(&mut self, r: Res<Push>, ok: &str) {
        if let Some(p) = self.set_err(r) {
            self.msg = match p {
                Push::Pushed => ok.into(),
                Push::NoRemote => "committed (no remote to push to)".into(),
                Push::Rejected => {
                    "push rejected: remote has changes, press s to sync, then p".into()
                }
            };
        }
    }

    /// Handle a sync/continue result.
    fn synced(&mut self, r: Res<Sync>, clean: &str) {
        match self.set_err(r) {
            Some(Sync::Clean) => {
                self.mode = Mode::Normal;
                self.msg = clean.into();
            }
            Some(Sync::Conflicts(p)) => {
                self.mode = Mode::Conflict;
                self.msg = format!(
                    "{} conflicted file(s): m mine, t remote, e edit, a mark, C continue, A abort",
                    p.len()
                );
            }
            None => {}
        }
    }

    fn main_key(&mut self, k: KeyEvent, repo: &dyn Repo) {
        let conflict = self.mode == Mode::Conflict;
        if k.modifiers.contains(KeyModifiers::CONTROL) {
            if k.code == KeyCode::Char('c') {
                self.quit = true;
            }
            return;
        }
        let page = PAGE;
        match k.code {
            KeyCode::Char('q') | KeyCode::Esc => self.quit = true,
            KeyCode::Char('?') => {
                self.back = self.mode.clone();
                self.mode = Mode::Help;
            }
            KeyCode::Tab => self.toggle_focus(),
            KeyCode::Char('h') | KeyCode::Left => self.focus = Focus::Left,
            KeyCode::Right => self.focus = Focus::Right,
            KeyCode::Char('l') => {
                let r = repo.log();
                if let Some(t) = self.set_err(r) {
                    self.log = t;
                    self.log_scroll = 0;
                    self.back = self.mode.clone();
                    self.mode = Mode::Log;
                }
            }
            KeyCode::Char(' ') if !conflict && self.focus == Focus::Left => self.toggle_stage(repo),
            KeyCode::Char('e') | KeyCode::Enter if !conflict => self.edit_selected(),
            KeyCode::Char('j') | KeyCode::Down => self.step(1, repo),
            KeyCode::Char('k') | KeyCode::Up => self.step(-1, repo),
            KeyCode::PageDown | KeyCode::Char(' ') => self.scroll += page,
            KeyCode::PageUp => self.scroll = self.scroll.saturating_sub(page),
            KeyCode::Char('g') => self.scroll = 0,
            KeyCode::Char('G') => self.scroll = usize::MAX,
            KeyCode::Char('r') => {
                if self.refresh(repo) {
                    self.msg = "refreshed".into();
                }
            }
            KeyCode::Char('f') => {
                let r = repo.fetch();
                if self.set_err(r).is_some() {
                    self.msg = "fetched".into();
                }
                self.refresh(repo);
            }
            KeyCode::Char('s') => {
                let r = repo.sync();
                self.synced(r, "synced, press p to push");
                self.refresh(repo);
            }
            KeyCode::Char('p') => {
                let r = repo.push();
                self.pushed(r, "pushed");
                self.refresh(repo);
            }
            KeyCode::Char('d') if !conflict && !self.list.is_empty() => {
                self.mode = Mode::Confirm(Confirm::One)
            }
            KeyCode::Char('D') if !conflict && !self.list.is_empty() => {
                self.mode = Mode::Confirm(Confirm::All)
            }
            KeyCode::Char('c') if !conflict => self.mode = Mode::Commit(String::new()),
            KeyCode::Char(ch) if conflict => self.conflict_key(ch, repo),
            _ => {}
        }
        self.clamp_scroll();
    }

    fn conflict_key(&mut self, ch: char, repo: &dyn Repo) {
        self.resolve_key(ch, repo);
        // The last file of an autostash pop: nothing to continue.
        if matches!(ch, 'm' | 't' | 'a') && self.mode == Mode::Normal {
            self.msg = "resolved: commit with c".into();
        }
    }

    fn resolve_key(&mut self, ch: char, repo: &dyn Repo) {
        let path = self.selected().map(|c| c.path.clone());
        match (ch, path) {
            ('m' | 't', Some(p)) => {
                let side = if ch == 'm' { Side::Mine } else { Side::Remote };
                let r = repo.resolve(&p, side);
                if self.set_err(r).is_some() {
                    self.msg = format!("resolved {p}");
                }
                self.refresh(repo);
            }
            ('e', Some(p)) => self.need_editor = Some(p),
            ('a', Some(p)) => {
                let r = repo.mark_resolved(&p);
                if self.set_err(r).is_some() {
                    self.msg = format!("marked {p} resolved");
                }
                self.refresh(repo);
            }
            ('C', _) => {
                let r = repo.continue_op();
                self.synced(r, "continued, press p to push");
                self.refresh(repo);
            }
            ('A', _) => {
                let r = repo.abort_op();
                if self.set_err(r).is_some() {
                    self.mode = Mode::Normal;
                    self.msg = "aborted".into();
                }
                self.refresh(repo);
            }
            _ => {}
        }
    }

    fn toggle_focus(&mut self) {
        self.focus = if self.focus == Focus::Left {
            Focus::Right
        } else {
            Focus::Left
        };
    }

    fn step(&mut self, d: isize, repo: &dyn Repo) {
        if self.focus == Focus::Right {
            self.scroll = if d > 0 {
                self.scroll + 1
            } else {
                self.scroll.saturating_sub(1)
            };
            return;
        }
        let n =
            (self.sel as isize + d).clamp(0, self.list.len().saturating_sub(1) as isize) as usize;
        if n != self.sel {
            self.sel = n;
            self.load_diff(repo, true);
        }
    }
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

fn prev_same(prev: &Option<String>, now: Option<&Change>) -> bool {
    matches!((prev, now), (Some(p), Some(c)) if *p == c.path)
}

#[cfg(test)]
mod tests {
    use super::super::repo::{Blame, Op};
    use super::*;
    use std::cell::RefCell;

    struct Fake {
        log: RefCell<Vec<String>>,
        st: RefCell<Status>,
        push: Res<Push>,
        sync: Res<Sync>,
        cont: Res<Sync>,
        fail: bool,
    }

    fn ch(p: &str, k: Kind) -> Change {
        Change {
            path: p.into(),
            kind: k,
        }
    }

    fn fake(changes: Vec<Change>) -> Fake {
        Fake {
            log: RefCell::new(vec![]),
            st: RefCell::new(Status {
                changes,
                ..Default::default()
            }),
            push: Ok(Push::Pushed),
            sync: Ok(Sync::Clean),
            cont: Ok(Sync::Clean),
            fail: false,
        }
    }

    impl Fake {
        fn rec(&self, s: String) -> Res<()> {
            self.log.borrow_mut().push(s);
            if self.fail {
                Err("boom".into())
            } else {
                Ok(())
            }
        }
        fn calls(&self) -> Vec<String> {
            self.log.borrow().clone()
        }
    }

    impl Repo for Fake {
        fn status(&self) -> Res<Status> {
            if self.fail {
                return Err("boom".into());
            }
            Ok(self.st.borrow().clone())
        }
        fn diff(&self, c: &Change) -> Res<String> {
            Ok(format!("diff {}\n+a\n-b\n", c.path))
        }
        fn discard(&self, c: &Change) -> Res<()> {
            self.rec(format!("discard {}", c.path))
        }
        fn discard_all(&self) -> Res<()> {
            self.rec("discard_all".into())
        }
        fn fetch(&self) -> Res<()> {
            self.rec("fetch".into())
        }
        fn commit_push(&self, m: &str) -> Res<Push> {
            self.rec(format!("commit {m}"))?;
            self.push.clone()
        }
        fn push(&self) -> Res<Push> {
            self.rec("push".into())?;
            self.push.clone()
        }
        fn sync(&self) -> Res<Sync> {
            self.rec("sync".into())?;
            self.sync.clone()
        }
        fn resolve(&self, p: &str, s: Side) -> Res<()> {
            self.rec(format!("resolve {p} {s:?}"))
        }
        fn mark_resolved(&self, p: &str) -> Res<()> {
            self.rec(format!("mark {p}"))
        }
        fn continue_op(&self) -> Res<Sync> {
            self.rec("continue".into())?;
            self.cont.clone()
        }
        fn abort_op(&self) -> Res<()> {
            self.rec("abort".into())
        }
        fn stage(&self, c: &Change) -> Res<()> {
            self.rec(format!("stage {}", c.path))
        }
        fn unstage(&self, c: &Change) -> Res<()> {
            self.rec(format!("unstage {}", c.path))
        }
        fn log(&self) -> Res<String> {
            if self.fail {
                return Err("boom".into());
            }
            Ok("c3 x\nc2 y\nc1 z\n".into())
        }
        fn head_text(&self, _: &str) -> Res<Option<String>> {
            Ok(None)
        }
        fn blame(&self, _: &str, _: usize, _: &str) -> Res<Blame> {
            Err("unused".into())
        }
    }

    #[test]
    fn space_toggles_stage_in_file_lane_and_scrolls_in_diff() {
        let f = fake(vec![
            ch("a", Kind::Modified),
            ch("b", Kind::Modified),
            ch("c", Kind::Modified),
            ch("u", Kind::Untracked),
        ]);
        {
            let mut s = f.st.borrow_mut();
            s.staged = vec!["b".into(), "c".into(), "u".into()];
            s.partial = vec!["c".into()];
        }
        let mut a = App::new();
        a.refresh(&f);
        for _ in 0..4 {
            a.key(k(' '), &f);
            a.key(k('j'), &f);
        }
        assert_eq!(f.calls(), ["stage a", "unstage b", "stage c", "stage u"]);
        a.key(kc(KeyCode::Tab), &f);
        a.key(k(' '), &f);
        assert_eq!((a.scroll, f.calls().len()), (2, 4));
    }

    #[test]
    fn log_view_scrolls_and_closes() {
        for close in [kc(KeyCode::Esc), k('q'), k('l')] {
            let f = two();
            let mut a = App::new();
            a.refresh(&f);
            a.key(k('l'), &f);
            assert_eq!(a.mode, Mode::Log);
            assert_eq!(a.log.lines().count(), 3);
            a.key(k('j'), &f);
            a.key(kc(KeyCode::Down), &f);
            a.key(k('j'), &f);
            assert_eq!(a.log_scroll, 2);
            a.key(k('k'), &f);
            assert_eq!(a.log_scroll, 1);
            a.key(k('G'), &f);
            assert_eq!(a.log_scroll, 2);
            a.key(k('g'), &f);
            a.key(kc(KeyCode::PageDown), &f);
            assert_eq!(a.log_scroll, 2);
            a.key(kc(KeyCode::PageUp), &f);
            assert_eq!((a.log_scroll, a.sel), (0, 0));
            a.key(close, &f);
            assert!(a.mode == Mode::Normal && !a.quit);
        }
        let (f, mut a) = conflicted();
        a.key(k('l'), &f);
        a.key(k('l'), &f);
        assert_eq!(a.mode, Mode::Conflict);
    }

    #[test]
    fn edit_keys() {
        let f = fake(vec![ch("a", Kind::Modified), ch("d", Kind::Deleted)]);
        let mut a = App::new();
        a.refresh(&f);
        for key in [k('e'), kc(KeyCode::Enter)] {
            a.key(key, &f);
            assert_eq!(a.need_editor.take().as_deref(), Some("a"));
        }
        a.key(k('j'), &f);
        for key in [k('e'), kc(KeyCode::Enter)] {
            a.msg.clear();
            a.key(key, &f);
            assert!(a.need_editor.is_none() && a.msg.contains("deleted"));
        }
        let copy = a.clone();
        assert_eq!(copy.sel, 1);
    }

    fn k(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }
    fn kc(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }
    fn two() -> Fake {
        fake(vec![
            ch("a.rs", Kind::Modified),
            ch("b.rs", Kind::Untracked),
        ])
    }
    fn conflicted() -> (Fake, App) {
        let f = fake(vec![
            ch("x", Kind::Conflicted),
            ch("y", Kind::Conflicted),
            ch("z", Kind::Modified),
        ]);
        f.st.borrow_mut().op = Some(Op::Rebase);
        let mut a = App::new();
        a.refresh(&f);
        a.mode = Mode::Conflict;
        a.refresh(&f);
        (f, a)
    }

    #[test]
    fn refresh_loads_list_and_diff_keeps_selection() {
        let f = two();
        let mut a = App::new();
        a.refresh(&f);
        assert_eq!(a.list.len(), 2);
        assert!(a.diff.starts_with("diff a.rs"));
        a.key(k('j'), &f);
        assert!(a.diff.starts_with("diff b.rs"));
        f.st.borrow_mut().changes.insert(0, ch("0.rs", Kind::Added));
        a.refresh(&f);
        assert_eq!(a.selected().unwrap().path, "b.rs");
        f.st.borrow_mut().changes.clear();
        a.refresh(&f);
        assert!(a.list.is_empty() && a.diff.is_empty());
    }

    #[test]
    fn navigation_focus_and_scroll() {
        let f = two();
        let mut a = App::new();
        a.refresh(&f);
        a.key(k('k'), &f);
        assert_eq!(a.sel, 0);
        a.key(kc(KeyCode::Down), &f);
        a.key(kc(KeyCode::Down), &f);
        assert_eq!(a.sel, 1);
        a.key(kc(KeyCode::Tab), &f);
        assert_eq!(a.focus, Focus::Right);
        a.key(k('j'), &f);
        assert_eq!((a.sel, a.scroll), (1, 1));
        a.key(k('j'), &f);
        a.key(k('j'), &f);
        assert_eq!(a.scroll, 2, "clamped to last diff line");
        a.key(k('g'), &f);
        assert_eq!(a.scroll, 0);
        a.key(k('G'), &f);
        assert_eq!(a.scroll, 2);
        a.key(kc(KeyCode::PageUp), &f);
        assert_eq!(a.scroll, 0);
        a.key(k('h'), &f);
        assert_eq!(a.focus, Focus::Left);
        a.key(kc(KeyCode::Right), &f);
        assert_eq!(a.focus, Focus::Right);
        a.key(kc(KeyCode::Left), &f);
        assert_eq!(a.focus, Focus::Left);
    }

    #[test]
    fn discard_one_needs_confirm() {
        let f = two();
        let mut a = App::new();
        a.refresh(&f);
        a.key(k('d'), &f);
        assert_eq!(a.mode, Mode::Confirm(Confirm::One));
        a.key(k('n'), &f);
        assert!(f.calls().is_empty() && a.mode == Mode::Normal);
        a.key(k('d'), &f);
        a.key(k('y'), &f);
        assert_eq!(f.calls(), ["discard a.rs"]);
        assert_eq!(a.msg, "discarded a.rs");
    }

    #[test]
    fn discard_all_confirm() {
        let f = two();
        let mut a = App::new();
        a.refresh(&f);
        a.key(k('D'), &f);
        assert_eq!(a.mode, Mode::Confirm(Confirm::All));
        a.key(k('y'), &f);
        assert_eq!(f.calls(), ["discard_all"]);
    }

    #[test]
    fn commit_input_edits_and_pushes() {
        let f = two();
        let mut a = App::new();
        a.refresh(&f);
        a.key(k('c'), &f);
        a.key(kc(KeyCode::Enter), &f);
        assert_eq!(a.msg, "empty commit message");
        a.key(k('h'), &f);
        a.key(k('i'), &f);
        a.key(k('x'), &f);
        a.key(kc(KeyCode::Backspace), &f);
        assert_eq!(a.mode, Mode::Commit("hi".into()));
        a.key(kc(KeyCode::Enter), &f);
        assert_eq!(f.calls(), ["commit hi"]);
        assert_eq!(a.mode, Mode::Normal);
        assert_eq!(a.msg, "committed and pushed");
        a.key(k('c'), &f);
        a.key(kc(KeyCode::Esc), &f);
        assert!(a.mode == Mode::Normal && !a.quit);
    }

    #[test]
    fn push_rejected_hints_sync_then_push() {
        let mut f = two();
        f.push = Ok(Push::Rejected);
        let mut a = App::new();
        a.refresh(&f);
        a.key(k('c'), &f);
        a.key(k('m'), &f);
        a.key(kc(KeyCode::Enter), &f);
        assert!(a.msg.contains("press s") && a.msg.contains("then p"));
        a.key(k('p'), &f);
        assert_eq!(f.calls(), ["commit m", "push"]);
        f.st.borrow_mut().op = None;
    }

    #[test]
    fn no_remote_message_and_push_key() {
        let mut f = two();
        f.push = Ok(Push::NoRemote);
        let mut a = App::new();
        a.key(k('p'), &f);
        assert!(a.msg.contains("no remote"));
    }

    #[test]
    fn fetch_refresh_sync_clean() {
        let f = two();
        let mut a = App::new();
        a.key(k('f'), &f);
        assert_eq!(a.msg, "fetched");
        a.key(k('r'), &f);
        assert_eq!(a.list.len(), 2);
        a.key(k('s'), &f);
        assert_eq!(f.calls(), ["fetch", "sync"]);
        assert!(a.msg.contains("press p"));
    }

    #[test]
    fn sync_conflicts_enters_conflict_mode() {
        let mut f = fake(vec![ch("x", Kind::Conflicted), ch("z", Kind::Modified)]);
        f.sync = Ok(Sync::Conflicts(vec!["x".into()]));
        f.st.borrow_mut().op = Some(Op::Rebase);
        let mut a = App::new();
        a.refresh(&f);
        a.key(k('s'), &f);
        assert_eq!(a.mode, Mode::Conflict);
        assert_eq!(a.list.len(), 1);
        assert_eq!(a.list[0].path, "x");
    }

    #[test]
    fn conflict_keys() {
        let (f, mut a) = conflicted();
        assert_eq!(a.list.len(), 2);
        a.key(k('m'), &f);
        a.key(k('t'), &f);
        a.key(k('a'), &f);
        a.key(k('d'), &f);
        assert_eq!(a.mode, Mode::Conflict, "d is not discard here");
        assert_eq!(f.calls(), ["resolve x Mine", "resolve x Remote", "mark x"]);
        a.key(k('e'), &f);
        assert_eq!(a.need_editor.take().as_deref(), Some("x"));
    }

    /// What git leaves after a finished or aborted operation.
    fn clear(f: &Fake) {
        let mut s = f.st.borrow_mut();
        s.op = None;
        s.changes.retain(|c| c.kind != Kind::Conflicted);
    }

    #[test]
    fn refresh_enters_and_leaves_conflict_mode() {
        let f = two();
        f.st.borrow_mut().op = Some(Op::Merge);
        let mut a = App::new();
        a.refresh(&f);
        assert_eq!(a.mode, Mode::Conflict);
        clear(&f);
        a.refresh(&f);
        assert_eq!(a.mode, Mode::Normal);
    }

    #[test]
    fn continue_and_abort() {
        let (mut f, mut a) = conflicted();
        f.cont = Ok(Sync::Conflicts(vec!["y".into()]));
        a.key(k('C'), &f);
        assert_eq!(a.mode, Mode::Conflict);
        f.cont = Ok(Sync::Clean);
        clear(&f);
        a.key(k('C'), &f);
        assert_eq!(a.mode, Mode::Normal);
        assert!(a.msg.contains("press p"));
        let (f, mut a) = conflicted();
        clear(&f);
        a.key(k('A'), &f);
        assert_eq!(f.calls(), ["abort"]);
        assert_eq!(a.mode, Mode::Normal);
    }

    #[test]
    fn errors_go_to_status_line() {
        let mut f = two();
        let mut a = App::new();
        a.refresh(&f);
        f.fail = true;
        for c in ['f', 's', 'p', 'r'] {
            a.msg.clear();
            a.key(k(c), &f);
            assert_eq!(a.msg, "boom", "{c}");
        }
        a.key(k('d'), &f);
        a.key(k('y'), &f);
        assert_eq!(a.msg, "boom");
        a.key(k('c'), &f);
        a.key(k('x'), &f);
        a.key(kc(KeyCode::Enter), &f);
        assert_eq!(a.msg, "boom");
    }

    #[test]
    fn help_and_quit() {
        let f = two();
        let mut a = App::new();
        a.key(k('?'), &f);
        assert_eq!(a.mode, Mode::Help);
        a.key(k('q'), &f);
        assert!(a.mode == Mode::Normal && !a.quit);
        a.key(k('q'), &f);
        assert!(a.quit);
        let mut a = App::new();
        a.key(kc(KeyCode::Esc), &f);
        assert!(a.quit);
    }
}
