//! The app: pure state + key dispatch (`mod.rs`), drawing in `view.rs`.
//!
//! Hook points for later lanes: [`Overlay`] (prompt/picker, checked first in `key`),
//! `editor_key` (vim modes), `leader` (Space chords), `Buf::save`.

mod buf;
mod style;
mod view;

pub use buf::Buf;
pub use style::Styles;

use crate::fsx::{Row, Tree};
use palette_edit::{Cmd, Motion};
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
}

/// Modal slot: swallows all keys while set. Pickers add variants.
#[derive(Debug, Clone)]
pub enum Overlay {
    Prompt(Prompt),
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
    pub msg: String,
    pub quit: bool,
    pub overlay: Option<Overlay>,
    pub styles: Styles,
    /// Space was pressed; the next key picks the chord.
    pub leader: bool,
    quit_armed: bool,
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
            let parent = path
                .parent()
                .map_or_else(|| PathBuf::from("/"), Path::to_path_buf);
            (parent, Some(path))
        };
        let mut app = App {
            tree: Tree::new(&root)?,
            root,
            tree_visible: true,
            tree_sel: 0,
            tree_scroll: 0,
            focus: Focus::Tree,
            bufs: Vec::new(),
            cur: 0,
            msg: String::new(),
            quit: false,
            overlay: None,
            styles: Styles::from_env(),
            leader: false,
            quit_armed: false,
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
        if let Some(i) = self.bufs.iter().position(|b| b.path == path) {
            self.cur = i;
        } else {
            match Buf::open(path) {
                Ok((b, note)) => {
                    self.bufs.push(b);
                    self.cur = self.bufs.len() - 1;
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
        if self.overlay.is_some() {
            return self.overlay_key(k);
        }
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        match (k.code, ctrl) {
            (KeyCode::Char('q'), true) => return self.try_quit(armed),
            (KeyCode::Char('s'), true) => return self.save(),
            (KeyCode::Char('h'), true) => return self.set_focus(Focus::Tree),
            (KeyCode::Char('l'), true) => return self.set_focus(Focus::Editor),
            // Tab is global for now; editor modes may take it over in insert mode.
            (KeyCode::Tab, _) => {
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

    fn set_focus(&mut self, f: Focus) {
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
            self.quit = true;
        } else {
            self.msg = "unsaved changes: press again to quit".into();
            self.quit_armed = true;
        }
    }

    fn save(&mut self) {
        let Some(b) = self.current_mut() else { return };
        self.msg = if b.read_only {
            "read-only".into()
        } else {
            match b.save() {
                Ok(()) => format!("saved {}", b.path.display()),
                Err(e) => format!("save failed: {e}"),
            }
        };
    }

    /// Overlay keys: Esc closes, Enter closes (submit hook), text edits the prompt.
    fn overlay_key(&mut self, k: KeyEvent) {
        let Some(Overlay::Prompt(p)) = &mut self.overlay else {
            return;
        };
        match k.code {
            KeyCode::Esc | KeyCode::Enter => self.overlay = None, // TODO(file-ops): submit
            KeyCode::Backspace => {
                p.text.pop();
            }
            KeyCode::Char(c) => p.text.push(c),
            _ => {}
        }
    }

    /// Space chords (`Space e` etc.); `Space f` / `/` / `b` arrive with the pickers.
    fn leader(&mut self, c: char) {
        match c {
            'e' => {
                self.tree_visible = !self.tree_visible;
                if !self.tree_visible {
                    self.set_focus(Focus::Editor);
                }
            }
            'f' | '/' | 'b' => self.msg = format!("Space {c}: not yet"),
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
                self.msg = "refreshed".into();
            }
            KeyCode::Char('.') => {
                let on = !self.tree.show_hidden();
                self.tree.set_show_hidden(on);
                self.msg = format!("hidden files {}", if on { "shown" } else { "hidden" });
            }
            KeyCode::Char(' ') => self.leader = true,
            KeyCode::Char('q') => self.try_quit(quit_armed),
            _ => {}
        }
        self.tree_sel = self.tree_sel.min(self.tree.rows().len().saturating_sub(1));
    }

    /// Editor-focus keys. Stub: arrows only; vim modes replace this.
    fn editor_key(&mut self, k: KeyEvent) {
        let now = self.now();
        let extend = k.modifiers.contains(KeyModifiers::SHIFT);
        let m = match k.code {
            KeyCode::Left => Motion::Left,
            KeyCode::Right => Motion::Right,
            KeyCode::Up => Motion::Up,
            KeyCode::Down => Motion::Down,
            KeyCode::Home => Motion::Home,
            KeyCode::End => Motion::End,
            KeyCode::PageUp => Motion::PageUp,
            KeyCode::PageDown => Motion::PageDown,
            _ => return,
        };
        if let Some(b) = self.current_mut() {
            b.editor.command(Cmd::Move(m, extend), now);
        }
    }
}
