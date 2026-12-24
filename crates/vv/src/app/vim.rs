//! Vim-ish editor modes: state, dispatch and editor helpers.
//!
//! `vim/`: `parse` (pending keys -> command), `motion` (pure motions/objects), `normal`
//! (commands, `.`), `ops` (operators, registers, paste), `visual`, `insert`, `cmdline`
//! (`/`, `:`, `*`), `comment` (`gc`), `ex` (ranges, `:s`, `:set`), `scroll` (Ctrl-d.., `zz`,
//! bracket match), `select` (Shift+arrows, mouse drag, Ctrl-c, moves by screen row). The system clipboard is `app::clipboard`.
//!
//! API for other lanes: [`App::mode`], `App::exec_command` (the `:` parser), `Vim::bar`
//! (bottom-bar input owned by the editor; independent of `Overlay`), `App::g_prefix`,
//! `App::bracket_prefix`.

mod cmdline;
mod comment;
mod ex;
mod insert;
mod motion;
mod normal;
mod ops;
mod parse;
mod scroll;
mod select;
mod visual;

pub(super) use insert::Ins;

use super::{App, Focus};
use palette_edit::pos::prev_boundary;
use palette_edit::{Cmd, Pos, Sel};
use ratatui::crossterm::event::KeyEvent;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Normal,
    Insert,
    /// Charwise (`v`), inclusive.
    Visual,
    /// Linewise (`V`).
    VisualLine,
}

/// Bottom-bar input: `/` search or `:` command.
#[derive(Clone, Debug)]
pub struct Bar {
    pub kind: char,
    pub text: String,
}

#[derive(Default)]
pub struct Vim {
    pub mode: Mode,
    pub bar: Option<Bar>,
    /// Keys of the command typed so far (see `parse`).
    pending: String,
    /// Unnamed register and whether it is linewise.
    reg: String,
    reg_lines: bool,
    /// The running command was prefixed with `"+`.
    clip: bool,
    /// Lines of the last visual selection sent to `:`.
    marks: Option<(usize, usize)>,
    pub(super) rnu: bool,
    pub(super) wrap: bool,
    /// Visual selection: anchor char and cursor char.
    anchor: Pos,
    head: Pos,
    /// Column `j`/`k` aim for, valid while the caret stays at the position.
    want: Option<(Pos, usize)>,
    find: Option<motion::Find>,
    session: insert::Session,
    dot: Option<normal::Dot>,
    drag: Option<select::Drag>,
    /// Buffer with an open undo group.
    group: Option<PathBuf>,
    last_search: String,
    /// `*`/`#`: match the whole word, case-sensitive.
    whole: bool,
    /// Last search direction is backwards (`#`).
    back: bool,
}

impl Vim {
    pub(super) fn new() -> Vim {
        Vim {
            wrap: true,
            ..Vim::default()
        }
    }

    /// A key was pressed: the mouse no longer drives the selection.
    pub(super) fn drop_drag(&mut self) {
        self.drag = None;
    }

    /// Normal mode, nothing pending, no bar (registers, `.` and last search stay).
    pub fn reset(&mut self) {
        self.mode = Mode::Normal;
        self.pending.clear();
        self.bar = None;
        self.want = None;
        self.drag = None;
        self.session = Default::default();
    }
}

impl App {
    pub fn mode(&self) -> Mode {
        self.vim.mode
    }

    pub(super) fn captures_tab(&self) -> bool {
        self.focus == Focus::Editor
            && !self.bufs.is_empty()
            && (self.vim.mode == Mode::Insert || self.vim.bar.is_some())
    }

    pub(super) fn editor_key(&mut self, k: KeyEvent) {
        if self.bufs.is_empty() {
            return;
        }
        if self.vim.bar.is_some() {
            return self.bar_key(k);
        }
        if std::mem::take(&mut self.leader) {
            if let ratatui::crossterm::event::KeyCode::Char(c) = k.code {
                self.leader(c);
            }
            return;
        }
        match self.vim.mode {
            Mode::Insert => self.insert_key(k),
            _ => self.command_key(k),
        }
        if self.vim.mode == Mode::Normal {
            self.clamp_normal();
        }
    }

    /// `g` followed by a key that is not a motion: `gd`, `gr`.
    fn g_prefix(&mut self, c: char) {
        if matches!(c, 'd' | 'r') && self.visual_head().is_some() {
            self.leave_visual();
        }
        match c {
            'd' => self.goto_definition(),
            'r' => self.references(),
            _ => {}
        }
    }

    /// `]x` / `[x`: `]c` `[c` jump between git hunks.
    fn bracket_prefix(&mut self, open: char, c: char) {
        if c == 'c' {
            self.hunk_jump(open == ']');
        }
    }

    /// The keys go elsewhere: end insert mode like Esc does.
    pub(super) fn leave_insert(&mut self) {
        if self.vim.mode == Mode::Insert {
            self.finish_insert();
        }
    }

    /// Buffer `i` was reloaded from disk: what pointed into the old one is gone.
    pub(super) fn buffer_swapped(&mut self, i: usize) {
        if i != self.cur {
            return;
        }
        self.vim.drag = None;
        match self.vim.mode {
            Mode::Insert => {
                self.vim.group = None;
                self.begin_change();
            }
            Mode::Visual | Mode::VisualLine => self.reset_modal(),
            Mode::Normal => {}
        }
    }

    // --- char-column helpers for the other lanes ---

    pub(super) fn cur_pos(&self) -> (usize, usize) {
        self.current().map_or((0, 0), |b| b.editor.cursor_chars())
    }

    pub(super) fn llen(&self, l: usize) -> usize {
        self.line(l).chars().count()
    }

    /// Caret (in visual mode: the visual cursor) to a char column.
    pub(super) fn goto(&mut self, l: usize, c: usize) {
        let s = self.line(l);
        let col = s.char_indices().nth(c).map_or(s.len(), |(i, _)| i);
        self.move_point(Pos::new(l, col));
    }

    // --- editor helpers ---

    pub(super) fn ed(&mut self, c: Cmd) {
        let now = self.now();
        if let Some(b) = self.bufs.get_mut(self.cur) {
            b.run(c, now);
        }
    }

    fn replace(&mut self, a: Pos, b: Pos, text: &str) {
        let now = self.now();
        if let Some(buf) = self.bufs.get_mut(self.cur) {
            buf.replace_range(a, b, text, now);
        }
    }

    /// Buffer lines a cursor may sit on (the empty one after a final newline is not a line).
    fn lines(&self) -> &[String] {
        let l = self
            .current()
            .map_or(&[][..], |b| b.editor.buffer().lines());
        match l {
            [rest @ .., last] if last.is_empty() && !rest.is_empty() => rest,
            _ => l,
        }
    }

    fn line(&self, l: usize) -> &str {
        self.current().map_or("", |b| b.editor.buffer().line(l))
    }

    /// Lines in the buffer, the trailing empty one included.
    fn raw_lines(&self) -> usize {
        self.current().map_or(1, |b| b.editor.buffer().line_count())
    }

    pub(super) fn last_line(&self) -> usize {
        self.lines().len().saturating_sub(1)
    }

    fn cursor(&self) -> Pos {
        self.current()
            .map_or_else(Pos::default, |b| b.editor.sel().head)
    }

    fn set_cursor(&mut self, p: Pos) {
        if let Some(b) = self.current_mut() {
            b.editor.set_sel(Sel::caret(p));
        }
    }

    /// Keep the normal-mode caret on a character.
    fn clamp_normal(&mut self) {
        let p = self.cursor();
        if p.line > self.last_line() {
            return self.set_cursor(Pos::new(self.last_line(), 0));
        }
        let s = self.line(p.line);
        if !s.is_empty() && p.col >= s.len() {
            let col = prev_boundary(s, s.len());
            self.set_cursor(Pos::new(p.line, col));
        }
    }

    pub(super) fn writable(&mut self) -> bool {
        if self.current().is_some_and(|b| b.read_only) {
            self.msg = "read-only buffer".into();
            false
        } else {
            true
        }
    }

    /// Edits until [`App::end_change`] undo as one step.
    fn begin_change(&mut self) {
        if let Some(b) = self.bufs.get_mut(self.cur) {
            b.editor.begin_group();
            self.vim.group = Some(b.path.clone());
        }
    }

    pub(super) fn end_change(&mut self) {
        let Some(path) = self.vim.group.take() else {
            return;
        };
        if let Some(b) = self.bufs.iter_mut().find(|b| b.path == path) {
            b.editor.end_group();
        }
    }
}
