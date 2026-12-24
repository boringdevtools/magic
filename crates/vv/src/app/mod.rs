//! The app: pure state + key dispatch (`mod.rs`), drawing in `view.rs`.
//!
//! Hook points for later lanes: [`Overlay`] (prompt/picker, checked first in `key`),
//! `editor_key` (vim modes), `leader` (Space chords), `Buf::save`.

mod buf;
mod clipboard;
mod complete;
mod git;
mod help;
mod linediff;
mod panel;
mod picker;
pub(crate) mod popup;
mod prompt;
mod replace;
mod run;
mod session;
pub(crate) mod style;
mod symbols;
mod view;
mod vim;

pub use buf::Buf;
pub(crate) use buf::pick_lang;
pub use clipboard::{Clipboard, system as system_clipboard};
pub use help::Help;
pub use linediff::Hunk;
pub(crate) use popup::{popup, wipe};
pub(crate) use session::default_dir;
pub use style::Styles;
pub(crate) use style::tint;
pub use vim::Mode;

use crate::fsx::{Row, Tree};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Tree,
    Editor,
}

/// One-line prompt in the bottom bar (file-op prompts, `:` commands plug in here).
#[derive(Debug, Default, Clone)]
pub struct Prompt {
    pub label: String,
    pub text: String,
    pub(crate) kind: prompt::Kind,
}

/// Modal slot: swallows all keys while set. Pickers add variants.
#[derive(Debug, Clone)]
pub enum Overlay {
    Prompt(Prompt),
    Picker(Box<picker::Picker>),
    /// The `Space h` hunk popup.
    Peek(git::Peek),
    Help(Help),
    Replace(Box<replace::Replace>),
}

pub struct App {
    pub root: PathBuf,
    pub tree: Tree,
    pub tree_visible: bool,
    pub tree_sel: usize,
    pub(crate) tree_scroll: usize,
    pub focus: Focus,
    pub bufs: Vec<Buf>,
    pub cur: usize,
    /// Recently used files, most recent first (start screen).
    pub recent: Vec<PathBuf>,
    pub msg: String,
    pub quit: bool,
    pub overlay: Option<Overlay>,
    pub styles: Styles,
    /// Space was pressed; the next key picks the chord.
    pub leader: bool,
    pub(crate) vim: vim::Vim,
    git: git::GitState,
    panel: Option<panel::Panel>,
    quit_armed: bool,
    /// No-op until [`App::set_clipboard`].
    clipboard: Box<dyn Clipboard>,
    /// Buffer and revision that a second `Space x` discards.
    close_armed: Option<(PathBuf, u64)>,
    jumps: symbols::Jumps,
    run: run::Run,
    apply: Option<replace::Apply>,
    completion: Option<complete::Completion>,
    pending_def: Option<symbols::Pending>,
    /// Session directory; None = nothing is loaded or saved.
    session: Option<PathBuf>,
    pub(crate) hit: session::Hit,
    last_disk: u64,
    clock: Box<dyn FnMut() -> u64>,
}

fn system_clock() -> Box<dyn FnMut() -> u64> {
    let t0 = std::time::Instant::now();
    Box::new(move || t0.elapsed().as_millis() as u64)
}

impl App {
    pub fn new(path: &Path) -> io::Result<App> {
        Self::with_clock(path, system_clock())
    }

    /// `clock` returns monotonic milliseconds (undo coalescing).
    pub fn with_clock(path: &Path, clock: Box<dyn FnMut() -> u64>) -> io::Result<App> {
        let path = path.canonicalize()?;
        let (root, file) = if path.is_dir() {
            (path, None)
        } else {
            let parent = path.parent().unwrap_or(Path::new("/"));
            // The repository (`.git` is a file in worktrees), else the file's directory.
            let repo = parent.ancestors().find(|d| d.join(".git").exists());
            let parent = repo.unwrap_or(parent).to_path_buf();
            (parent, Some(path))
        };
        let mut app = App {
            git: git::GitState::new(&root),
            panel: None,
            tree: Tree::new(&root)?,
            root,
            tree_visible: true,
            tree_sel: 0,
            tree_scroll: 0,
            focus: Focus::Tree,
            bufs: Vec::new(),
            cur: 0,
            recent: Vec::new(),
            msg: String::new(),
            quit: false,
            overlay: None,
            styles: Styles::from_env(),
            leader: false,
            vim: vim::Vim::new(),
            quit_armed: false,
            clipboard: Box::new(clipboard::Off),
            close_armed: None,
            jumps: symbols::Jumps::default(),
            run: run::Run::default(),
            apply: None,
            completion: None,
            pending_def: None,
            session: None,
            hit: session::Hit::default(),
            last_disk: 0,
            clock,
        };
        if let Some(f) = file {
            app.open_file(&f);
            if !app.bufs.is_empty() {
                app.focus = Focus::Editor;
            }
        }
        Ok(app)
    }

    pub fn now(&mut self) -> u64 {
        (self.clock)()
    }

    pub fn current(&self) -> Option<&Buf> {
        self.bufs.get(self.cur)
    }

    pub fn current_mut(&mut self) -> Option<&mut Buf> {
        self.bufs.get_mut(self.cur)
    }

    /// Open (or switch to) a file, reveal it in the tree.
    pub fn open_file(&mut self, path: &Path) {
        let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let path = path.as_path();
        let before = self.cur;
        if let Some(i) = self.bufs.iter().position(|b| b.path == path) {
            self.cur = i;
            if i != before {
                self.reset_modal();
            }
        } else {
            match Buf::open(path) {
                Ok((b, note)) => {
                    self.bufs.push(b);
                    self.cur = self.bufs.len() - 1;
                    self.reset_modal();
                    self.session_restore();
                    if let Some(n) = note {
                        self.msg = n;
                    }
                }
                Err(e) => {
                    self.msg = format!("{}: {e}", path.display());
                    return;
                }
            }
        }
        self.tree.reveal(path);
        if let Some(i) = self.tree.rows().iter().position(|r| r.path == path) {
            self.tree_sel = i;
        }
    }

    pub fn key(&mut self, k: KeyEvent) {
        let armed = std::mem::take(&mut self.quit_armed);
        self.msg.clear();
        self.vim.drop_drag();
        self.git.on_input();
        if self.panel_shown() {
            return self.panel_key(k);
        }
        let close_chord =
            k.code == KeyCode::Char(' ') || (self.leader && k.code == KeyCode::Char('x'));
        if !close_chord {
            self.close_armed = None;
        }
        if self.overlay.is_some() {
            return self.overlay_key(k);
        }
        if self.complete_key(k) || self.output_key(k) {
            return;
        }
        if k.code == KeyCode::F(1) {
            return self.open_help();
        }
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let capt = self.captures_tab();
        let mut k = k;
        if capt && ctrl && matches!(k.code, KeyCode::Char('h')) {
            // Terminals send Backspace as Ctrl-h.
            k = KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE);
        }
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        match (k.code, ctrl) {
            (KeyCode::Char('q'), true) => {
                self.leader = false;
                return self.try_quit(armed);
            }
            (KeyCode::Char('s'), true) => {
                self.leader = false;
                self.save(false);
                return;
            }
            (KeyCode::Char('h'), true) if !capt => return self.set_focus(Focus::Tree),
            (KeyCode::Char('l'), true) if !capt => return self.set_focus(Focus::Editor),
            // Tab is global for now; editor modes may take it over in insert mode.
            (KeyCode::Tab, _) if !capt => {
                if self.can_jump_forward() {
                    return self.jump(true);
                }
                let pane_next = self.focus == Focus::Editor || self.bufs.is_empty();
                if pane_next && self.output_open() {
                    return self.output_focus(true);
                }
                let f = if self.focus == Focus::Tree {
                    Focus::Editor
                } else {
                    Focus::Tree
                };
                return self.set_focus(f);
            }
            _ => {}
        }
        match self.focus {
            Focus::Tree => self.tree_key(k, armed),
            Focus::Editor => self.editor_key(k),
        }
    }

    /// Back to a clean modal state (after the current buffer changed or went away).
    pub(crate) fn reset_modal(&mut self) {
        self.end_change();
        self.vim.reset();
        self.leader = false;
    }

    /// Bracketed paste: insert mode, the `/` `:` bar, a prompt or a picker query; else ignored.
    pub fn paste(&mut self, text: &str) {
        let line: String = text.chars().filter(|c| !c.is_control()).collect();
        self.git.on_input();
        if self.panel_shown() {
            return self.panel_paste(&line);
        }
        match &mut self.overlay {
            Some(Overlay::Peek(_)) => {}
            Some(Overlay::Prompt(p)) => {
                if !matches!(p.kind, prompt::Kind::Delete(_)) {
                    p.text.push_str(&line);
                }
            }
            Some(Overlay::Picker(_)) => self.picker_paste(&line),
            Some(Overlay::Help(_)) => {}
            Some(Overlay::Replace(_)) => self.replace_paste(&line),
            None => {
                if self.focus != Focus::Editor || self.bufs.is_empty() || self.output_focused() {
                    return;
                }
                if self.vim.bar.is_some() {
                    self.bar_paste(&line);
                } else if self.vim.mode == Mode::Insert {
                    let t = text.replace("\r\n", "\n").replace('\r', "\n");
                    self.insert_text(t);
                }
            }
        }
    }

    fn set_focus(&mut self, f: Focus) {
        self.leader = false;
        if f == Focus::Tree && !self.tree_visible {
            self.tree_visible = true;
        }
        if f == Focus::Editor && self.bufs.is_empty() {
            self.msg = "no open file".into();
            return;
        }
        self.focus = f;
    }

    fn try_quit(&mut self, armed: bool) {
        if armed || !self.bufs.iter().any(Buf::dirty) {
            self.shutdown();
        } else {
            self.msg = "unsaved changes: press again to quit".into();
            self.quit_armed = true;
        }
    }

    /// Finish what must not be cut off, save the session and quit. A job dies with the app.
    pub fn shutdown(&mut self) {
        self.finish_apply();
        self.session_store();
        self.quit = true;
    }

    /// Save the current buffer; `force` overwrites a file changed on disk. False = failed.
    fn save(&mut self, force: bool) -> bool {
        if self.git_mutating() {
            self.msg = "git is running".into();
            return false;
        }
        let Some(b) = self.bufs.get_mut(self.cur) else {
            return true;
        };
        let mut ok = true;
        self.msg = if b.read_only {
            "read-only".into()
        } else if b.stale && !force {
            ok = false;
            "changed on disk, :w! to overwrite".into()
        } else {
            match if force { b.overwrite() } else { b.save() } {
                Ok(()) => {
                    let p = b.path.strip_prefix(&self.root).unwrap_or(&b.path);
                    format!("saved {}", p.display())
                }
                Err(e) => {
                    ok = false;
                    format!("save failed: {e}")
                }
            }
        };
        self.git.refresh();
        self.session_store();
        ok
    }

    /// Overlay keys: Esc closes, Enter closes (submit hook), text edits the prompt.
    fn overlay_key(&mut self, k: KeyEvent) {
        if matches!(self.overlay, Some(Overlay::Peek(_))) {
            self.overlay = None;
            return;
        }
        if self.picker_key(k) {
            return;
        }
        match self.overlay {
            Some(Overlay::Prompt(_)) => self.prompt_key(k),
            Some(Overlay::Help(_)) => self.help_key(k),
            Some(Overlay::Replace(_)) => self.replace_key(k),
            _ => {}
        }
    }

    /// Space chords (`Space e` etc.); `Space f` / `/` / `b` arrive with the pickers.
    fn leader(&mut self, c: char) {
        // The output pane can pass a chord on while a selection is still up.
        if self.visual_head().is_some() {
            self.reset_modal();
        }
        match c {
            'e' => {
                self.tree_visible = !self.tree_visible;
                if !self.tree_visible {
                    self.set_focus(Focus::Editor);
                }
            }
            'w' => {
                self.vim.wrap = !self.vim.wrap;
                let on = if self.vim.wrap { "on" } else { "off" };
                self.msg = format!("line wrap {on}");
            }
            'f' => self.open_picker(picker::Kind::Files),
            '/' => self.open_picker(picker::Kind::Grep),
            'b' => self.open_picker(picker::Kind::Buffers),
            'c' => self.open_picker(picker::Kind::Changes),
            'g' => self.open_panel(),
            'h' if self.focus == Focus::Editor => self.peek_hunk(),
            'u' if self.focus == Focus::Editor => self.revert_hunk(),
            'B' if self.focus == Focus::Editor => self.blame_line(),
            'x' => self.close_buffer(),
            's' => self.file_symbols_picker(),
            'S' => self.project_symbols_picker(),
            '?' => self.open_help(),
            'R' => self.open_replace(),
            'r' => self.open_run(),
            _ => {}
        }
    }

    fn tree_rows(&self) -> Vec<Row> {
        self.tree.rows()
    }

    fn tree_key(&mut self, k: KeyEvent, quit_armed: bool) {
        if std::mem::take(&mut self.leader) {
            if let KeyCode::Char(c) = k.code {
                self.leader(c);
            }
            return;
        }
        let rows = self.tree_rows();
        let last = rows.len().saturating_sub(1);
        self.tree_sel = self.tree_sel.min(last);
        let row = rows.get(self.tree_sel).cloned();
        match k.code {
            KeyCode::Char('j') | KeyCode::Down => self.tree_sel = (self.tree_sel + 1).min(last),
            KeyCode::Char('k') | KeyCode::Up => self.tree_sel = self.tree_sel.saturating_sub(1),
            KeyCode::Char('l') | KeyCode::Right | KeyCode::Enter => {
                let Some(r) = row else { return };
                if !r.is_dir {
                    self.open_file(&r.path);
                    if !self.bufs.is_empty() {
                        self.focus = Focus::Editor;
                    }
                } else if k.code == KeyCode::Enter {
                    self.tree.toggle(&r.path);
                } else if !r.open {
                    self.tree.expand(&r.path);
                } else if self.tree_sel < last {
                    self.tree_sel += 1; // first child
                }
            }
            KeyCode::Char('h') | KeyCode::Left => {
                let Some(r) = row else { return };
                if r.is_dir && r.open {
                    self.tree.collapse(&r.path);
                } else if let Some(i) = rows[..self.tree_sel]
                    .iter()
                    .rposition(|p| p.is_dir && p.depth + 1 == r.depth)
                {
                    self.tree_sel = i;
                }
            }
            KeyCode::Char('R') => {
                self.tree.refresh();
                self.git.refresh();
                self.msg = "refreshed".into();
            }
            KeyCode::Char('.') => {
                let on = !self.tree.show_hidden();
                self.tree.set_show_hidden(on);
                self.msg = format!("hidden files {}", if on { "shown" } else { "hidden" });
            }
            KeyCode::Char(' ') => self.leader = true,
            KeyCode::Char('?') => self.open_help(),
            KeyCode::Char(c @ '1'..='9') if self.bufs.is_empty() => {
                // Start screen: open a recent file.
                if let Some(p) = self.recent.get(c as usize - '1' as usize).cloned() {
                    self.open_file(&p);
                    if !self.bufs.is_empty() {
                        self.focus = Focus::Editor;
                    }
                }
            }
            KeyCode::Char('q') => self.try_quit(quit_armed),
            KeyCode::Char(c @ ('a' | 'r' | 'd' | 'c')) => {
                self.fileop_key(c);
            }
            _ => {}
        }
        self.tree_sel = self.tree_sel.min(self.tree.rows().len().saturating_sub(1));
    }
}
