//! Insert mode: typing, auto-indent, counts.

use super::Mode;
use super::normal::Dot;
use crate::app::App;
use crate::hl::Lang;
use palette_edit::pos::prev_boundary;
use palette_edit::{Cmd, Motion, Pos};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// One input of an insert session.
#[derive(Clone)]
pub enum Ins {
    Key(KeyCode),
    Paste(String),
    /// An auto-closed pair: replayed as decided, not by the context at the repeat.
    Pair(char, char),
    /// Stepped over a closer.
    Skip(char),
    /// Backspace inside an empty pair.
    Unpair(char, char),
    /// The accepted completion's suffix.
    Complete(String),
}

#[derive(Default)]
pub struct Session {
    count: usize,
    /// `o` or `O`: every repetition opens its own line.
    open: Option<char>,
    typed: Vec<Ins>,
    /// Line whose indent was added automatically (dropped if nothing else gets typed).
    auto: Option<usize>,
    pub dot: Option<Dot>,
    /// Started by a click inside insert mode: with nothing typed, `.` stays as it was.
    restarted: bool,
}

fn blank_prefix(s: &str) -> &str {
    &s[..s.len() - s.trim_start_matches([' ', '\t']).len()]
}

impl App {
    pub(super) fn start_insert(&mut self, count: usize, open: Option<char>, auto: Option<usize>) {
        if self.writable() {
            self.vim.mode = Mode::Insert;
            self.vim.session = Session {
                count: count.min(10_000),
                open,
                auto,
                ..Session::default()
            };
        }
    }

    /// Bracketed paste in insert mode.
    pub(in crate::app) fn insert_text(&mut self, t: String) {
        if self.writable() {
            self.type_in(Ins::Paste(t));
        }
    }

    pub(super) fn insert_key(&mut self, k: KeyEvent) {
        if k.modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return;
        }
        if k.modifiers.contains(KeyModifiers::SHIFT) && self.select_from_insert(k.code) {
            return;
        }
        match k.code {
            KeyCode::Esc => self.finish_insert(),
            code => self.type_in(Ins::Key(code)),
        }
    }

    pub(super) fn type_in(&mut self, i: Ins) {
        let i = match i {
            Ins::Key(KeyCode::Char(c)) => self.auto_pair(c).unwrap_or(i),
            Ins::Key(KeyCode::Backspace) => self.auto_unpair().unwrap_or(i),
            i => i,
        };
        self.apply(&i);
        self.vim.session.typed.push(i);
    }

    fn apply(&mut self, i: &Ins) {
        let code = match i {
            Ins::Paste(t) | Ins::Complete(t) => return self.ed(Cmd::Insert(t.clone())),
            Ins::Key(c) => *c,
            Ins::Pair(open, close) => {
                self.ed(Cmd::Insert(format!("{open}{close}")));
                return self.ed(Cmd::Move(Motion::Left, false));
            }
            Ins::Skip(c) => {
                let p = self.cursor();
                return if self.line(p.line)[p.col..].starts_with(*c) {
                    self.ed(Cmd::Move(Motion::Right, false))
                } else {
                    self.ed(Cmd::Insert(c.to_string()))
                };
            }
            Ins::Unpair(open, close) => {
                let p = self.cursor();
                let (before, after) = self.line(p.line).split_at(p.col);
                if before.ends_with(*open) && after.starts_with(*close) {
                    self.ed(Cmd::Move(Motion::Right, false));
                    self.ed(Cmd::Backspace);
                }
                return self.ed(Cmd::Backspace);
            }
        };
        match code {
            KeyCode::Char(c) => self.ed(Cmd::Insert(c.to_string())),
            KeyCode::Tab => {
                let unit = self
                    .current()
                    .map_or_else(String::new, |b| b.indent.clone());
                self.ed(Cmd::Insert(unit));
            }
            KeyCode::Enter => self.break_line(),
            KeyCode::Backspace => self.ed(Cmd::Backspace),
            KeyCode::Delete => self.ed(Cmd::Delete),
            KeyCode::Left => self.ed(Cmd::Move(Motion::Left, false)),
            KeyCode::Right => self.ed(Cmd::Move(Motion::Right, false)),
            KeyCode::Up => self.ed(Cmd::Move(Motion::Up, false)),
            KeyCode::Down => self.ed(Cmd::Move(Motion::Down, false)),
            KeyCode::Home => self.ed(Cmd::Move(Motion::Home, false)),
            KeyCode::End => self.ed(Cmd::Move(Motion::End, false)),
            KeyCode::PageUp => self.ed(Cmd::Move(Motion::PageUp, false)),
            KeyCode::PageDown => self.ed(Cmd::Move(Motion::PageDown, false)),
            _ => {}
        }
    }

    /// The indent of a line following `head`.
    fn indent_after(&self, head: &str) -> String {
        let mut indent = blank_prefix(head).to_string();
        let Some(b) = self.current() else {
            return indent;
        };
        let yaml = b.hl.as_ref().is_some_and(|h| h.lang() == Lang::Yaml);
        let t = head.trim_end();
        if t.ends_with(['{', '(', '[']) || (yaml && t.ends_with(':')) {
            indent.push_str(&b.indent);
        }
        indent
    }

    /// Enter: split the line at the caret, auto-indented.
    pub(super) fn break_line(&mut self) {
        let p = self.cursor();
        let indent = self.indent_after(&self.line(p.line)[..p.col]);
        let stale = self.vim.session.auto == Some(p.line) && self.line(p.line).trim().is_empty();
        let from = if stale { Pos::new(p.line, 0) } else { p };
        // Blanks after the caret would add to the new indent.
        let rest = &self.line(p.line)[p.col..];
        let to = Pos::new(p.line, p.col + blank_prefix(rest).len());
        let head = &self.line(p.line)[..p.col];
        let next = rest.trim_start_matches([' ', '\t']);
        // Between brackets the closer gets its own line, at the opener's indent.
        let between = [('{', '}'), ('(', ')'), ('[', ']')]
            .iter()
            .any(|&(o, c)| head.ends_with(o) && next.starts_with(c));
        if between {
            let base = blank_prefix(head).to_string();
            self.replace(from, to, &format!("\n{indent}\n{base}"));
            self.set_cursor(Pos::new(p.line + 1, indent.len()));
        } else {
            self.replace(from, to, &format!("\n{indent}"));
        }
        self.vim.session.auto = Some(p.line + 1);
    }

    /// `o` / `O`; returns the new line.
    pub(super) fn open_line(&mut self, which: char) -> usize {
        let l = self.cursor().line;
        let s = self.line(l);
        if which == 'o' {
            let end = Pos::new(l, s.len());
            let indent = self.indent_after(s);
            self.replace(end, end, &format!("\n{indent}"));
            l + 1
        } else {
            let indent = blank_prefix(s).to_string();
            let at = Pos::new(l, 0);
            self.replace(at, at, &format!("{indent}\n"));
            self.set_cursor(Pos::new(l, indent.len()));
            l
        }
    }

    fn strip_auto_indent(&mut self) {
        let p = self.cursor();
        let auto = self.vim.session.auto.take();
        let s = self.line(p.line);
        if auto == Some(p.line) && !s.is_empty() && s.trim().is_empty() {
            let end = Pos::new(p.line, s.len());
            self.replace(Pos::new(p.line, 0), end, "");
        }
    }

    /// Esc: repeat for the count, leave insert mode and close the change.
    pub(super) fn finish_insert(&mut self) {
        let typed = std::mem::take(&mut self.vim.session.typed);
        for _ in 1..self.vim.session.count {
            // `O` too repeats below the line just typed.
            if self.vim.session.open.is_some() {
                self.strip_auto_indent();
                let auto = self.open_line('o');
                self.vim.session.auto = Some(auto);
            }
            for i in &typed {
                self.apply(i);
            }
        }
        let auto = self.vim.session.auto;
        self.strip_auto_indent();
        // A new empty last line in a file without a final newline needs one to exist.
        let p = self.cursor();
        if auto == Some(p.line)
            && p.line > 0
            && p.line + 1 == self.raw_lines()
            && self.line(p.line).is_empty()
        {
            self.replace(p, p, "\n");
            self.set_cursor(p);
        }
        self.vim.mode = Mode::Normal;
        let p = self.cursor();
        if p.col > 0 {
            let col = prev_boundary(self.line(p.line), p.col);
            self.set_cursor(Pos::new(p.line, col));
        }
        self.end_change();
        self.keep_dot(typed);
    }

    /// The finished session becomes what `.` repeats.
    fn keep_dot(&mut self, typed: Vec<Ins>) {
        let restarted = self.vim.session.restarted && typed.is_empty();
        if let Some(mut dot) = self.vim.session.dot.take()
            && !restarted
        {
            dot.ins = typed;
            self.vim.dot = Some(dot);
        }
    }

    /// The caret is about to be clicked elsewhere in insert mode: what was typed is one
    /// undo step and one `.`. Follow with [`App::insert_resume`].
    pub(in crate::app) fn insert_pause(&mut self) {
        self.strip_auto_indent();
        self.end_change();
        let typed = std::mem::take(&mut self.vim.session.typed);
        self.keep_dot(typed);
    }

    pub(in crate::app) fn insert_resume(&mut self) {
        self.begin_change();
        self.vim.session = Session {
            count: 1,
            restarted: true,
            dot: Some(Dot::insert()),
            ..Session::default()
        };
    }

    /// The completion candidate at the caret: `old` (the one before) out, `new` in.
    /// False = `new` did not fit.
    pub(in crate::app) fn complete_with(&mut self, old: usize, new: &str) -> bool {
        if old > 0 {
            let p = self.cursor();
            let from = Pos::new(p.line, p.col.saturating_sub(old));
            self.replace(from, p, "");
            let typed = &mut self.vim.session.typed;
            if let Some(i) = typed.iter().rposition(|i| matches!(i, Ins::Complete(_))) {
                typed.remove(i);
            }
        }
        if new.is_empty() {
            return false;
        }
        let rev = self.current().map(|b| b.editor.rev());
        self.type_in(Ins::Complete(new.to_string()));
        rev != self.current().map(|b| b.editor.rev())
    }
}
