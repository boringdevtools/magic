//! Charwise and linewise visual mode.

use super::Mode;
use super::motion::{self, Motion, TextRange};
use super::ops::past;
use super::parse::{Action, Mv, Parsed};
use crate::app::App;
use palette_edit::pos::{next_boundary, prev_boundary, snap};
use palette_edit::{Pos, Sel};

impl App {
    /// The visual cursor, when selecting (the editor caret sits past an inclusive selection).
    pub(in crate::app) fn visual_head(&self) -> Option<Pos> {
        matches!(self.vim.mode, Mode::Visual | Mode::VisualLine).then_some(self.vim.head)
    }

    /// Lines whose newline is selected, first to last.
    pub(in crate::app) fn visual_newlines(&self) -> Option<(usize, usize)> {
        let head = self.visual_head()?;
        let (a, b) = (self.vim.anchor.min(head), self.vim.anchor.max(head));
        if self.vim.mode == Mode::VisualLine || b.col >= self.line(b.line).len() {
            Some((a.line, b.line))
        } else {
            (b.line > a.line).then(|| (a.line, b.line - 1))
        }
    }

    pub(super) fn enter_visual(&mut self, mode: Mode, count: Option<usize>) {
        let p = self.cursor();
        self.vim.mode = mode;
        self.vim.anchor = p;
        self.vim.head = p;
        if let Some(n) = count {
            self.vim.head.line = p.line.saturating_add(n - 1).min(self.last_line());
            self.vim.head.col = snap(self.line(self.vim.head.line), p.col);
        }
        self.show_selection();
    }

    pub(super) fn leave_visual(&mut self) {
        self.vim.mode = Mode::Normal;
        self.set_cursor(self.vim.head);
    }

    /// `p` past its char; past a line end = past the newline.
    fn after(&self, p: Pos) -> Pos {
        let s = self.line(p.line);
        if p.col < s.len() {
            Pos::new(p.line, past(s, p.col))
        } else if p.line + 1 < self.raw_lines() {
            Pos::new(p.line + 1, 0)
        } else {
            p
        }
    }

    fn selection(&self) -> TextRange {
        let (a, b) = (self.vim.anchor, self.vim.head);
        if self.vim.mode == Mode::VisualLine {
            self.lines_range(a.line, b.line)
        } else {
            TextRange {
                start: a.min(b),
                end: self.after(a.max(b)),
                linewise: false,
            }
        }
    }

    /// The visual cursor, else the caret.
    pub(super) fn point(&self) -> Pos {
        self.visual_head().unwrap_or_else(|| self.cursor())
    }

    /// Move the visual cursor (extending the selection), else the caret.
    pub(super) fn move_point(&mut self, p: Pos) {
        if self.visual_head().is_some() {
            self.vim.head = p;
            self.show_selection();
        } else {
            self.set_cursor(p);
        }
    }

    fn show_selection(&mut self) {
        let r = self.selection();
        let back = self.vim.head < self.vim.anchor;
        let (anchor, head) = if back {
            (r.end, r.start)
        } else {
            (r.start, r.end)
        };
        let show = self.vim.head;
        if let Some(b) = self.current_mut() {
            b.editor.set_sel_showing(Sel { anchor, head }, show);
        }
    }

    /// Size of the selection, for `.`.
    pub(super) fn visual_extent(&self) -> (Mode, usize, usize) {
        let (a, b) = (self.vim.anchor, self.vim.head);
        let (a, b) = (a.min(b), a.max(b));
        let from = if a.line == b.line { a.col } else { 0 };
        let s = self.line(b.line);
        let (mut col, mut chars) = (from, 0);
        while col < b.col {
            col = next_boundary(s, col);
            chars += 1;
        }
        (self.vim.mode, b.line - a.line, chars)
    }

    /// Select the same size again from the cursor.
    pub(super) fn reselect(&mut self, mode: Mode, lines: usize, chars: usize) {
        let a = self.cursor();
        let line = (a.line + lines).min(self.last_line());
        let s = self.line(line);
        let from = if lines == 0 { a.col } else { 0 };
        let col = (0..chars).fold(from, |c, _| next_boundary(s, c));
        self.vim.mode = mode;
        self.vim.anchor = a;
        self.vim.head = Pos::new(line, col);
        self.show_selection();
    }

    pub(super) fn visual_exec(&mut self, cmd: Parsed) {
        let n = cmd.count.unwrap_or(1);
        match cmd.action {
            Action::Move(m) => {
                let from = self.vim.head;
                let Some(t) = self.target(m, cmd.count, from) else {
                    return;
                };
                let mut to = t.pos;
                // `$` takes the newline too.
                if m == Mv::To(Motion::LineEnd) {
                    to.col = self.line(to.line).len();
                }
                self.vim.head = to;
                self.keep_want(m, to);
                self.show_selection();
            }
            Action::Obj(o, around) => {
                let head = self.vim.head;
                let Some(r) = motion::text_object(self.lines(), head, o, around, n) else {
                    return;
                };
                if r.linewise {
                    self.vim.mode = Mode::VisualLine;
                    self.vim.head = Pos::new(r.end.line, 0);
                } else if r.start == r.end {
                    return;
                } else if r.end.col == 0 {
                    let l = r.end.line - 1;
                    self.vim.head = Pos::new(l, self.line(l).len());
                } else {
                    let col = prev_boundary(self.line(r.end.line), r.end.col);
                    self.vim.head = Pos::new(r.end.line, col);
                }
                self.vim.anchor = r.start;
                self.show_selection();
            }
            Action::Key(c @ ('v' | 'V')) => {
                let mode = if c == 'v' {
                    Mode::Visual
                } else {
                    Mode::VisualLine
                };
                if self.vim.mode == mode {
                    self.leave_visual();
                } else {
                    self.vim.mode = mode;
                    self.show_selection();
                }
            }
            Action::Key('o') => {
                std::mem::swap(&mut self.vim.anchor, &mut self.vim.head);
                self.show_selection();
            }
            Action::Key(c @ ('d' | 'x' | 'y' | 'c' | 's' | '>' | '<' | 'u' | 'U' | '~')) => {
                // `>` `<` take the lines of the two ends, not the newline past them.
                let r = if matches!(c, '>' | '<') {
                    self.lines_range(self.vim.anchor.line, self.vim.head.line)
                } else {
                    self.selection()
                };
                self.vim.mode = Mode::Normal;
                self.set_cursor(r.start.min(self.vim.head));
                let op = match c {
                    'x' => 'd',
                    's' => 'c',
                    c => c,
                };
                self.operate(op, r, n);
            }
            Action::Key(c @ ('p' | 'P')) => self.visual_put(c == 'p', n),
            Action::Key('J') => {
                let (a, b) = (self.vim.anchor.line, self.vim.head.line);
                self.vim.mode = Mode::Normal;
                self.set_cursor(Pos::new(a.min(b), 0));
                self.join(a.abs_diff(b) + 1);
            }
            Action::Key(':') => {
                let (a, b) = (self.vim.anchor.line, self.vim.head.line);
                self.vim.marks = Some((a.min(b), a.max(b)));
                self.leave_visual();
                self.vim.bar = Some(super::Bar {
                    kind: ':',
                    text: "'<,'>".into(),
                });
            }
            Action::Key(c @ ('/' | 'n' | 'N' | '*' | '#')) => match c {
                '/' => {
                    self.vim.bar = Some(super::Bar {
                        kind: c,
                        text: String::new(),
                    })
                }
                'n' | 'N' => self.search_jump(c == 'n', n),
                _ => self.search_word(c == '#', n),
            },
            _ => {}
        }
    }

    /// Replace the selection with the register; `p` leaves the replaced text in it.
    fn visual_put(&mut self, keep_old: bool, count: usize) {
        let Some((text, linewise)) = self.register_times(count) else {
            return;
        };
        let r = self.selection();
        self.vim.mode = Mode::Normal;
        // The replaced text goes to the unnamed register only.
        self.vim.clip = false;
        let old = if r.linewise {
            (r.start.line..=r.end.line)
                .map(|l| format!("{}\n", self.line(l)))
                .collect()
        } else {
            self.current()
                .map_or_else(String::new, |b| b.editor.buffer().slice(r.start, r.end))
        };
        let new = match (r.linewise, linewise) {
            (true, true) => text.strip_suffix('\n').unwrap_or(&text).to_string(),
            (false, true) => format!("\n{text}"),
            _ => text,
        };
        self.replace(r.start, r.end, &new);
        // Charwise on one line: on the last pasted char.
        let mut at = r.start;
        if !r.linewise && !new.contains('\n') {
            at.col += new.len() - new.chars().next_back().map_or(0, char::len_utf8);
        }
        self.set_cursor(at);
        if keep_old {
            self.set_register(old, r.linewise, false);
        }
    }
}
