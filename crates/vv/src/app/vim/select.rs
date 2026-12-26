//! Selecting without vim keys: Shift+arrows, mouse drag, Ctrl-c; and cursor moves by screen row.

use super::Mode;
use super::motion;
use super::parse::{Action, Parsed};
use crate::app::App;
use palette_edit::pos::{next_boundary, prev_boundary};
use palette_edit::wrap::{breaks, col_at_cell, str_cells};
use palette_edit::{Cmd, Pos, view};
use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Position;

/// The left button went down on the text and is still held.
#[derive(Clone, Copy)]
pub struct Drag {
    anchor: Pos,
    /// Screen row of the press.
    y: u16,
    at: Position,
}

impl App {
    /// `from` moved by `n` screen rows, with the column to aim for next; None = no row there.
    /// `past`: a caret between characters may sit after the last one.
    pub(super) fn row_step(
        &self,
        from: Pos,
        n: usize,
        down: bool,
        past: bool,
    ) -> Option<(Pos, usize)> {
        let o = self.current()?.editor.options();
        let lines = self.lines();
        let starts = |l: usize| {
            let mut s = vec![0];
            if o.wrap {
                s.extend(breaks(&lines[l], o.cols).into_iter().map(|b| b as usize));
            }
            s
        };
        let last = lines.len().checked_sub(1)?;
        let mut line = from.line.min(last);
        let mut rows = starts(line);
        let mut row = rows.partition_point(|&s| s <= from.col) - 1;
        let want = match self.vim.want {
            Some((p, w)) if p == from => w,
            _ => motion::column(lines, from),
        };
        // The aim is a column of the whole line; on screen it counts from the row's start.
        let cell = match want {
            usize::MAX => want,
            w => w.saturating_sub(str_cells(&lines[line][..rows[row]])),
        };
        let start = (line, row);
        let mut left = n;
        while left > 0 {
            if down {
                let step = left.min(rows.len() - 1 - row);
                row += step;
                left -= step;
                if left == 0 || line == last {
                    break;
                }
                line += 1;
                rows = starts(line);
                row = 0;
            } else {
                let step = left.min(row);
                row -= step;
                left -= step;
                if left == 0 || line == 0 {
                    break;
                }
                line -= 1;
                rows = starts(line);
                row = rows.len() - 1;
            }
            left -= 1;
        }
        if (line, row) == start {
            return None;
        }
        let s = &lines[line];
        let end = rows.get(row + 1).copied().unwrap_or(s.len());
        let open_end = past && end == s.len();
        let col = col_at_cell(s, rows[row], end, cell, open_end);
        let want = cell.saturating_add(str_cells(&s[..rows[row]]));
        Some((Pos::new(line, col), want))
    }

    /// Cursor (or the selection's end) by `n` screen rows; false = already at the edge.
    pub(super) fn move_rows(&mut self, n: usize, down: bool) -> bool {
        let Some((p, want)) = self.row_step(self.point(), n, down, false) else {
            return false;
        };
        self.move_point(p);
        self.vim.want = Some((p, want));
        true
    }

    fn page(&self) -> usize {
        self.current()
            .map_or(1, |b| view::page(b.editor.options().rows))
    }

    /// Shift + a cursor key in normal or visual mode; false = another key.
    pub(super) fn select_key(&mut self, k: KeyCode) -> bool {
        use KeyCode::{Down, End, Home, Left, PageDown, PageUp, Right, Up};
        if !matches!(k, Left | Right | Up | Down | Home | End | PageUp | PageDown) {
            return false;
        }
        if self.vim.mode == Mode::Normal {
            self.enter_visual(Mode::Visual, None);
        }
        let p = self.point();
        let s = self.line(p.line);
        let end = prev_boundary(s, s.len());
        let col = match k {
            Left => prev_boundary(s, p.col),
            Right => next_boundary(s, p.col).min(end),
            Home => 0,
            End => end,
            _ => {
                let n = match k {
                    PageUp | PageDown => self.page(),
                    _ => 1,
                };
                self.move_rows(n, matches!(k, Down | PageDown));
                return true;
            }
        };
        self.move_point(Pos::new(p.line, col));
        true
    }

    /// The character (or newline) before a caret.
    fn before(&self, p: Pos) -> Pos {
        if p.col > 0 {
            Pos::new(p.line, prev_boundary(self.line(p.line), p.col))
        } else if p.line > 0 {
            Pos::new(p.line - 1, self.line(p.line - 1).len())
        } else {
            p
        }
    }

    /// The same keys in insert mode: the caret sits between characters, so the selection is
    /// what it passes over. Ends insert mode.
    pub(super) fn select_from_insert(&mut self, k: KeyCode) -> bool {
        let at = self.cursor();
        let len = self.line(at.line).len();
        let rows = |n, down| self.row_step(at, n, down, true).map_or(at, |(p, _)| p);
        let to = match k {
            KeyCode::Left => self.before(at),
            KeyCode::Right if at.col < len => {
                Pos::new(at.line, next_boundary(self.line(at.line), at.col))
            }
            KeyCode::Right if at.line < self.last_line() => Pos::new(at.line + 1, 0),
            KeyCode::Right => at,
            KeyCode::Home => Pos::new(at.line, 0),
            KeyCode::End => Pos::new(at.line, len),
            KeyCode::Up => rows(1, false),
            KeyCode::Down => rows(1, true),
            KeyCode::PageUp => rows(self.page(), false),
            KeyCode::PageDown => rows(self.page(), true),
            _ => return false,
        };
        if to == at {
            return true;
        }
        let (anchor, head) = if to > at {
            (at, self.before(to))
        } else {
            (self.before(at), to)
        };
        self.finish_insert();
        self.select_chars(anchor, head);
        true
    }

    /// Charwise selection from one character to another, both included.
    fn select_chars(&mut self, anchor: Pos, head: Pos) {
        let Some(b) = self.current() else { return };
        // Leaving insert mode may have dropped an automatic indent.
        let (anchor, head) = (
            b.editor.buffer().clamp(anchor),
            b.editor.buffer().clamp(head),
        );
        self.vim.mode = Mode::Visual;
        self.vim.anchor = anchor;
        self.move_point(head);
    }

    /// Ctrl-c on a selection.
    pub(super) fn copy_selection(&mut self) {
        self.visual_exec(Parsed {
            count: None,
            action: Action::Key('y'),
            clip: false,
        });
        let (n, what) = if self.vim.reg_lines {
            (self.vim.reg.lines().count(), "line")
        } else {
            (self.vim.reg.chars().count(), "character")
        };
        let s = if n == 1 { "" } else { "s" };
        self.msg = format!("copied {n} {what}{s}");
    }

    /// The character under a screen position, moved into the text if it is outside.
    fn char_at(&mut self, at: Position) -> Pos {
        let (r, text_x) = (self.hit.editor, self.hit.text_x);
        let row = at.y.clamp(r.y, r.bottom().saturating_sub(1).max(r.y)) - r.y;
        let last = self.last_line();
        let Some(b) = self.current_mut() else {
            return Pos::default();
        };
        let cell = at.x.saturating_sub(text_x) as usize + b.hscroll;
        let mut p = b.editor.pos_at(row as usize, cell);
        // The empty line after a final newline is no place for the cursor.
        if p.line > last {
            p = Pos::new(last, 0);
        }
        let s = b.editor.buffer().line(p.line);
        Pos::new(p.line, p.col.min(prev_boundary(s, s.len())))
    }

    /// Left button down on the text (the cursor is placed there already in insert mode).
    pub(in crate::app) fn drag_start(&mut self, at: Position) {
        let anchor = self.char_at(at);
        if self.vim.mode == Mode::Normal {
            self.set_cursor(anchor);
        }
        self.vim.drag = Some(Drag {
            anchor,
            y: at.y,
            at,
        });
    }

    /// The pointer is held above or below the text: scroll that way. Without a row above the
    /// text, its first row counts, unless the drag started there.
    fn drag_scroll(&self) -> Option<isize> {
        let (d, r) = (self.vim.drag?, self.hit.editor);
        if d.at.y >= r.bottom() {
            Some(1)
        } else if d.at.y < r.y || (d.at.y == 0 && d.y > 0) {
            Some(-1)
        } else {
            None
        }
    }

    pub(in crate::app) fn drag_to(&mut self, at: Position) {
        let Some(d) = &mut self.vim.drag else { return };
        d.at = at;
        let anchor = d.anchor;
        if let Some(n) = self.drag_scroll() {
            self.ed(Cmd::Scroll(n));
        }
        let head = self.char_at(at);
        // Within the pressed character it is still a click.
        if self.visual_head().is_none() && head == anchor {
            return;
        }
        self.leave_insert();
        self.select_chars(anchor, head);
    }

    /// Keep scrolling while the pointer rests past the edge.
    pub(in crate::app) fn drag_tick(&mut self) -> bool {
        let Some(d) = self.vim.drag.filter(|_| self.drag_scroll().is_some()) else {
            return false;
        };
        self.drag_to(d.at);
        true
    }

    pub(in crate::app) fn drag_end(&mut self) {
        if self.vim.drag.take().is_some() && self.visual_head().is_some() {
            self.msg = "y or Ctrl-c copies, Esc cancels".into();
        }
    }
}
