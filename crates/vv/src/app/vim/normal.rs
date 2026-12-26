//! Normal/visual command keys, motions, the commands of normal mode and `.`.

use super::motion::{self, Motion, Target};
use super::parse::{Action, Mv, Parse, Parsed, What, parse};
use super::{Mode, insert::Ins};
use crate::app::App;
use palette_edit::pos::next_boundary;
use palette_edit::{Cmd, FindCmd, Motion as EdMotion, Pos};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// The last change, for `.`.
#[derive(Clone)]
pub struct Dot {
    pub cmd: Parsed,
    /// Visual operator: mode, extra lines, chars.
    pub visual: Option<(Mode, usize, usize)>,
    /// What was typed in the insert session it started.
    pub ins: Vec<Ins>,
}

impl Dot {
    /// A plain `i`.
    pub(super) fn insert() -> Dot {
        let cmd = Parsed {
            count: None,
            action: Action::Key('i'),
            clip: false,
        };
        Dot {
            cmd,
            visual: None,
            ins: Vec::new(),
        }
    }
}

fn is_change(a: &Action, visual: bool) -> bool {
    let keys = if visual {
        "dxcs><uU~pPJ"
    } else {
        "xXsSCDiaIAoOJ~pP"
    };
    match *a {
        Action::Op(c, _) => c != 'y',
        Action::Replace(_) | Action::Comment => true,
        Action::Key(c) => keys.contains(c),
        _ => false,
    }
}

impl App {
    /// A key in normal or visual mode.
    pub(super) fn command_key(&mut self, k: KeyEvent) {
        let visual = self.vim.mode != Mode::Normal;
        if k.modifiers.contains(KeyModifiers::CONTROL) {
            let n = std::mem::take(&mut self.vim.pending).parse().unwrap_or(1);
            match k.code {
                KeyCode::Char('c') if visual => self.copy_selection(),
                KeyCode::Char('r') if !visual && self.writable() => {
                    for _ in 0..n.min(1000) {
                        self.ed(Cmd::Redo);
                    }
                }
                KeyCode::Char(c @ ('d' | 'u' | 'f' | 'b')) => self.scroll_keys(c, n),
                KeyCode::Char(c @ ('o' | 'i')) if !visual => self.jump(c == 'i'),
                _ => {}
            }
            return;
        }
        if self.vim.pending.is_empty() {
            if k.modifiers.contains(KeyModifiers::SHIFT) && self.select_key(k.code) {
                return;
            }
            match k.code {
                // The lines selected whole: a row inside one would change nothing.
                KeyCode::Up | KeyCode::Down if self.vim.mode != Mode::VisualLine => {
                    self.move_rows(1, k.code == KeyCode::Down);
                    return;
                }
                _ => {}
            }
        }
        let c = match k.code {
            KeyCode::Char(c) => c,
            KeyCode::Left => 'h',
            KeyCode::Right => 'l',
            KeyCode::Up => 'k',
            KeyCode::Down => 'j',
            KeyCode::Home => '0',
            KeyCode::End => '$',
            KeyCode::Delete => 'x',
            KeyCode::Enter if self.vim.pending.ends_with('r') => '\n',
            KeyCode::Esc => {
                if !std::mem::take(&mut self.vim.pending).is_empty() {
                } else if visual {
                    self.leave_visual();
                } else {
                    self.ed(Cmd::Find(FindCmd::Close));
                }
                return;
            }
            KeyCode::PageUp | KeyCode::PageDown if !visual => {
                let m = if k.code == KeyCode::PageUp {
                    EdMotion::PageUp
                } else {
                    EdMotion::PageDown
                };
                return self.ed(Cmd::Move(m, false));
            }
            _ => return,
        };
        self.vim.pending.push(c);
        match parse(&self.vim.pending, visual) {
            Parse::More => {}
            Parse::Bad => self.vim.pending.clear(),
            Parse::Done(p) => {
                self.vim.pending.clear();
                self.run(p);
            }
        }
    }

    /// Run a command; a change is one undo step (its insert session included) and sets `.`.
    fn run(&mut self, cmd: Parsed) {
        let visual = self.vim.mode != Mode::Normal;
        if !visual && cmd.action == Action::Key('.') {
            return self.repeat_dot(cmd.count);
        }
        if !is_change(&cmd.action, visual) {
            return self.exec(cmd, visual);
        }
        if !self.writable() {
            return;
        }
        let dot = Dot {
            cmd,
            visual: visual.then(|| self.visual_extent()),
            ins: Vec::new(),
        };
        let rev = self.current().map(|b| b.editor.rev());
        self.begin_change();
        self.exec(cmd, visual);
        if self.vim.mode == Mode::Insert {
            self.vim.session.dot = Some(dot);
        } else {
            self.end_change();
            if rev != self.current().map(|b| b.editor.rev()) {
                self.vim.dot = Some(dot);
            }
        }
    }

    fn repeat_dot(&mut self, count: Option<usize>) {
        let Some(mut dot) = self.vim.dot.clone() else {
            return;
        };
        if let Some((mode, lines, chars)) = dot.visual {
            self.reselect(mode, lines, chars);
        } else if count.is_some() {
            dot.cmd.count = count;
        }
        self.run(dot.cmd);
        if self.vim.mode == Mode::Insert {
            for i in dot.ins {
                self.type_in(i);
            }
            self.finish_insert();
        } else if self.vim.mode != Mode::Normal {
            self.leave_visual();
        }
    }

    fn exec(&mut self, cmd: Parsed, visual: bool) {
        self.vim.clip = cmd.clip;
        self.dispatch(cmd, visual);
        self.vim.clip = false;
    }

    fn dispatch(&mut self, cmd: Parsed, visual: bool) {
        let count = cmd.count;
        match cmd.action {
            Action::G(c) => self.g_prefix(c),
            Action::Bracket(open, c) => self.bracket_prefix(open, c),
            Action::Comment => self.comment(visual, count),
            Action::Z(c) => self.z_key(c),
            _ if visual => self.visual_exec(cmd),
            Action::Move(m) => {
                if let Some(t) = self.target(m, count, self.cursor()) {
                    if matches!(m, Mv::To(Motion::DocStart | Motion::DocEnd)) {
                        self.record_jump();
                    }
                    self.set_cursor(t.pos);
                    self.keep_want(m, t.pos);
                }
            }
            Action::Op(op, what) => self.operator(op, what, count),
            Action::Replace(c) => self.replace_chars(c, count.unwrap_or(1)),
            Action::Key(c) => self.key_command(c, count),
            Action::Obj(..) => {}
        }
    }

    /// Where a motion goes; also remembers `f`/`t` for `;`.
    pub(super) fn target(&mut self, m: Mv, count: Option<usize>, from: Pos) -> Option<Target> {
        let m = match m {
            Mv::To(m) => {
                if let Motion::Find(f) = m {
                    self.vim.find = Some(f);
                }
                m
            }
            Mv::Again(reverse) => {
                let mut f = self.vim.find?;
                if reverse {
                    f = f.reversed();
                }
                f.repeat = true;
                Motion::Find(f)
            }
        };
        let want = match self.vim.want {
            Some((p, w)) if p == from => w,
            _ => motion::column(self.lines(), from),
        };
        // Remember the column over short lines.
        if matches!(m, Motion::Up | Motion::Down) {
            self.vim.want = Some((from, want));
        }
        motion::motion(self.lines(), from, m, count, want)
    }

    pub(super) fn keep_want(&mut self, m: Mv, at: Pos) {
        self.vim.want = match (m, self.vim.want) {
            (Mv::To(Motion::Up | Motion::Down), Some((_, w))) => Some((at, w)),
            (Mv::To(Motion::LineEnd), _) => Some((at, usize::MAX)),
            _ => None,
        };
    }

    fn key_command(&mut self, c: char, count: Option<usize>) {
        let n = count.unwrap_or(1);
        let p = self.cursor();
        let line = self.line(p.line);
        let len = line.len();
        let after = next_boundary(line, p.col);
        let indent = len - line.trim_start().len();
        let right = What::Move(Mv::To(Motion::Right));
        let end = What::Move(Mv::To(Motion::LineEnd));
        match c {
            'x' => self.operator('d', right, count),
            'X' => self.operator('d', What::Move(Mv::To(Motion::Left)), count),
            // On an empty line there is nothing to take, but `s` still inserts.
            's' if len == 0 => self.start_insert(1, None, None),
            's' => self.operator('c', right, count),
            'S' => self.operator('c', What::Lines, count),
            'C' => self.operator('c', end, count),
            'D' => self.operator('d', end, count),
            'Y' => self.operator('y', What::Lines, count),
            'i' => self.start_insert(n, None, None),
            'a' => self.insert_at(Pos::new(p.line, after), n),
            'I' => self.insert_at(Pos::new(p.line, indent), n),
            'A' => self.insert_at(Pos::new(p.line, len), n),
            'o' | 'O' => {
                if self.writable() {
                    let auto = self.open_line(c);
                    self.start_insert(n, Some(c), Some(auto));
                }
            }
            'H' | 'L' => self.cycle_buffer(c == 'L'),
            'J' => self.join(n),
            '~' => self.toggle_case(n),
            'p' | 'P' => self.put(c == 'P', n),
            'u' => {
                if self.writable() {
                    for _ in 0..n.min(1000) {
                        self.ed(Cmd::Undo);
                    }
                }
            }
            'v' => self.enter_visual(Mode::Visual, None),
            'V' => self.enter_visual(Mode::VisualLine, count),
            '/' | ':' => {
                self.vim.bar = Some(super::Bar {
                    kind: c,
                    text: String::new(),
                })
            }
            'n' | 'N' => self.search_jump(c == 'n', n),
            '*' | '#' => self.search_word(c == '#', n),
            ' ' => self.leader = true,
            _ => {}
        }
    }

    fn insert_at(&mut self, p: Pos, count: usize) {
        if self.writable() {
            self.set_cursor(p);
            self.start_insert(count, None, None);
        }
    }
}
