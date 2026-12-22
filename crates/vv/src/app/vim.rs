//! Vim-ish editor modes: normal / insert / visual-line, `/` search and `:` commands.
//!
//! API for other lanes: [`App::mode`], `App::exec_command` (the `:` parser), `Vim::bar`
//! (bottom-bar input owned by the editor; independent of `Overlay`).

use super::{App, Focus};
use palette_edit::find::find_all;
use palette_edit::{Cmd, FindCmd, Motion, Pos};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Normal,
    Insert,
    /// Visual-line (`v` and `V` both select whole lines).
    Visual,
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
    pending: Option<char>,
    reg: String,
    reg_lines: bool,
    anchor: usize,
    line: usize,
    last_search: String,
}

fn class(c: char) -> u8 {
    if c.is_whitespace() {
        0
    } else if c.is_alphanumeric() || c == '_' {
        1
    } else {
        2
    }
}

impl Vim {
    /// Normal mode, no pending operator, no bar (registers and last search stay).
    pub fn reset(&mut self) {
        self.mode = Mode::Normal;
        self.pending = None;
        self.bar = None;
    }
}

impl App {
    pub(super) fn insert_text(&mut self, t: String) {
        if self.writable() {
            self.ed(Cmd::Insert(t));
        }
    }

    /// The keys go elsewhere: end insert mode like Esc does.
    pub(super) fn leave_insert(&mut self) {
        if self.vim.mode == Mode::Insert {
            self.insert_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        }
    }

    pub(super) fn bar_paste(&mut self, s: &str) {
        let Some(bar) = &mut self.vim.bar else { return };
        bar.text.push_str(s);
        if bar.kind == '/' {
            let t = bar.text.clone();
            self.ed(Cmd::Find(FindCmd::Query(t)));
        }
    }

    pub fn mode(&self) -> Mode {
        self.vim.mode
    }

    pub(super) fn captures_tab(&self) -> bool {
        self.focus == Focus::Editor
            && !self.bufs.is_empty()
            && (self.vim.mode == Mode::Insert || self.vim.bar.is_some())
    }

    pub(super) fn ed(&mut self, c: Cmd) -> Option<String> {
        let now = self.now();
        let b = self.bufs.get_mut(self.cur)?;
        b.run(c, now).clipboard
    }

    pub(super) fn cur_pos(&self) -> (usize, usize) {
        self.current().map_or((0, 0), |b| b.editor.cursor_chars())
    }

    fn line_text(&self, l: usize) -> String {
        self.current()
            .map(|b| b.editor.buffer().line(l).to_string())
            .unwrap_or_default()
    }

    pub(super) fn llen(&self, l: usize) -> usize {
        self.line_text(l).chars().count()
    }

    fn nlines(&self) -> usize {
        self.current().map_or(1, |b| b.editor.buffer().line_count())
    }

    /// Last line a cursor may sit on (the empty line after a final newline is not a line).
    pub(super) fn last_line(&self) -> usize {
        let n = self.nlines();
        if n > 1 && self.llen(n - 1) == 0 {
            n - 2
        } else {
            n - 1
        }
    }

    pub(super) fn goto(&mut self, l: usize, c: usize) {
        if let Some(b) = self.current_mut() {
            b.editor.set_cursor_chars(l, c);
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

    pub(super) fn editor_key(&mut self, k: KeyEvent) {
        if self.bufs.is_empty() {
            return;
        }
        if self.vim.bar.is_some() {
            return self.bar_key(k);
        }
        if std::mem::take(&mut self.leader) {
            if let KeyCode::Char(c) = k.code {
                self.leader(c);
            }
            return;
        }
        match self.vim.mode {
            Mode::Normal => {
                self.normal_key(k);
                if self.vim.mode == Mode::Normal {
                    let (l, c) = self.cur_pos();
                    if l > self.last_line() {
                        let last = self.last_line();
                        self.goto(last, 0);
                        return;
                    }
                    let n = self.llen(l);
                    if n > 0 && c >= n {
                        self.goto(l, n - 1);
                    }
                }
            }
            Mode::Insert => self.insert_key(k),
            Mode::Visual => self.visual_key(k),
        }
    }

    fn mv(&mut self, m: Motion) {
        self.ed(Cmd::Move(m, false));
    }

    fn normal_key(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if let Some(p) = self.vim.pending.take() {
            match (p, k.code) {
                (']', KeyCode::Char('c')) => self.hunk_jump(true),
                ('[', KeyCode::Char('c')) => self.hunk_jump(false),
                ('g', KeyCode::Char('g')) => {
                    self.record_jump();
                    self.goto(0, 0);
                }
                ('g', KeyCode::Char('d')) => self.goto_definition(),
                ('g', KeyCode::Char('r')) => self.references(),
                ('d', KeyCode::Char('d')) => self.dd(),
                ('y', KeyCode::Char('y')) => self.yank_line(),
                _ => {}
            }
            return;
        }
        let (l, c) = self.cur_pos();
        let len = self.llen(l);
        match k.code {
            KeyCode::Char('r') if ctrl => {
                if self.writable() {
                    self.ed(Cmd::Redo);
                }
            }
            KeyCode::Char('o') if ctrl => self.jump(false),
            KeyCode::Char('i') if ctrl => self.jump(true),
            _ if ctrl => {}
            KeyCode::Char('H') => self.cycle_buffer(false),
            KeyCode::Char('L') => self.cycle_buffer(true),
            KeyCode::Esc => {
                self.ed(Cmd::Find(FindCmd::Close));
            }
            KeyCode::Char('h') | KeyCode::Left => self.goto(l, c.saturating_sub(1)),
            KeyCode::Char('l') | KeyCode::Right => self.goto(l, (c + 1).min(len.saturating_sub(1))),
            KeyCode::Char('j') | KeyCode::Down => self.mv(Motion::Down),
            KeyCode::Char('k') | KeyCode::Up => self.mv(Motion::Up),
            KeyCode::PageUp => self.mv(Motion::PageUp),
            KeyCode::PageDown => self.mv(Motion::PageDown),
            KeyCode::Home | KeyCode::Char('0') => self.goto(l, 0),
            KeyCode::End | KeyCode::Char('$') => self.goto(l, len.saturating_sub(1)),
            KeyCode::Char('w') => {
                let (a, b) = self.word_fwd(l, c);
                self.goto(a, b);
            }
            KeyCode::Char('b') => {
                let (a, b) = self.word_back(l, c);
                self.goto(a, b);
            }
            KeyCode::Char('G') => {
                self.record_jump();
                let last = self.last_line();
                self.goto(last, 0);
            }
            KeyCode::Char('g' | 'd' | 'y' | ']' | '[') => {
                if let KeyCode::Char(ch) = k.code {
                    self.vim.pending = Some(ch);
                }
            }
            KeyCode::Char('i') => self.enter_insert(l, c),
            KeyCode::Char('a') => self.enter_insert(l, if len > 0 { c + 1 } else { 0 }),
            KeyCode::Char('I') => self.enter_insert(l, 0),
            KeyCode::Char('A') => self.enter_insert(l, len),
            KeyCode::Char('o') => {
                if self.writable() {
                    self.goto(l, len);
                    self.ed(Cmd::Newline);
                    self.vim.mode = Mode::Insert;
                }
            }
            KeyCode::Char('O') => {
                if self.writable() {
                    self.goto(l, 0);
                    self.ed(Cmd::Insert("\n".into()));
                    self.goto(l, 0);
                    self.vim.mode = Mode::Insert;
                }
            }
            KeyCode::Char('x') | KeyCode::Delete => {
                if len > 0 && self.writable() {
                    self.goto(l, c);
                    self.ed(Cmd::Move(Motion::Right, true));
                    if let Some(t) = self.ed(Cmd::Cut) {
                        self.vim.reg = t;
                        self.vim.reg_lines = false;
                    }
                }
            }
            KeyCode::Char('p') => self.put_reg(false),
            KeyCode::Char('P') => self.put_reg(true),
            KeyCode::Char('u') => {
                if self.writable() {
                    self.ed(Cmd::Undo);
                }
            }
            KeyCode::Char('v' | 'V') => {
                self.vim.mode = Mode::Visual;
                self.vim.anchor = l;
                self.vim.line = l;
                self.vis_select();
            }
            KeyCode::Char('/') => {
                self.vim.bar = Some(Bar {
                    kind: '/',
                    text: String::new(),
                })
            }
            KeyCode::Char(':') => {
                self.vim.bar = Some(Bar {
                    kind: ':',
                    text: String::new(),
                })
            }
            KeyCode::Char('n') => self.search_jump(true),
            KeyCode::Char('N') => self.search_jump(false),
            KeyCode::Char(' ') => self.leader = true,
            _ => {}
        }
    }

    fn enter_insert(&mut self, l: usize, c: usize) {
        if self.writable() {
            self.goto(l, c);
            self.vim.mode = Mode::Insert;
        }
    }

    fn insert_key(&mut self, k: KeyEvent) {
        let mods = k.modifiers;
        if mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) {
            return;
        }
        match k.code {
            KeyCode::Esc => {
                self.vim.mode = Mode::Normal;
                let (l, c) = self.cur_pos();
                self.goto(l, c.saturating_sub(1));
            }
            KeyCode::Char(ch) => {
                if !self.auto_pair(ch) {
                    self.ed(Cmd::Insert(ch.to_string()));
                }
            }
            KeyCode::Tab => {
                self.ed(Cmd::Insert("\t".into()));
            }
            KeyCode::Enter => {
                self.ed(Cmd::Newline);
            }
            KeyCode::Backspace => {
                if !self.auto_unpair() {
                    self.ed(Cmd::Backspace);
                }
            }
            KeyCode::Delete => {
                self.ed(Cmd::Delete);
            }
            KeyCode::Left => self.mv(Motion::Left),
            KeyCode::Right => self.mv(Motion::Right),
            KeyCode::Up => self.mv(Motion::Up),
            KeyCode::Down => self.mv(Motion::Down),
            KeyCode::Home => self.mv(Motion::Home),
            KeyCode::End => self.mv(Motion::End),
            KeyCode::PageUp => self.mv(Motion::PageUp),
            KeyCode::PageDown => self.mv(Motion::PageDown),
            _ => {}
        }
    }

    // --- registers, lines ---

    fn yank_line(&mut self) {
        let (l, _) = self.cur_pos();
        self.vim.reg = format!("{}\n", self.line_text(l));
        self.vim.reg_lines = true;
    }

    fn dd(&mut self) {
        if !self.writable() {
            return;
        }
        self.yank_line();
        let (l, _) = self.cur_pos();
        self.goto(l, 0);
        self.ed(Cmd::Cut);
    }

    fn put_reg(&mut self, before: bool) {
        if self.vim.reg.is_empty() || !self.writable() {
            return;
        }
        let text = self.vim.reg.clone();
        let (l, c) = self.cur_pos();
        if self.vim.reg_lines {
            if before {
                self.goto(l, 0);
                self.ed(Cmd::Insert(text));
                self.goto(l, 0);
            } else if l + 1 < self.nlines() {
                self.goto(l + 1, 0);
                self.ed(Cmd::Insert(text));
                self.goto(l + 1, 0);
            } else {
                let len = self.llen(l);
                self.goto(l, len);
                self.ed(Cmd::Insert(format!("\n{}", text.trim_end_matches('\n'))));
                self.goto(l + 1, 0);
            }
        } else {
            let at = if !before && self.llen(l) > 0 {
                c + 1
            } else {
                c
            };
            self.goto(l, at);
            self.ed(Cmd::Insert(text));
            self.mv(Motion::Left);
        }
    }

    // --- words ---

    fn word_fwd(&self, mut l: usize, mut c: usize) -> (usize, usize) {
        let n = self.nlines();
        let mut ch: Vec<char> = self.line_text(l).chars().collect();
        if let Some(&x) = ch.get(c) {
            let k = class(x);
            if k != 0 {
                while c < ch.len() && class(ch[c]) == k {
                    c += 1;
                }
            }
        }
        loop {
            while c < ch.len() && class(ch[c]) == 0 {
                c += 1;
            }
            if c < ch.len() {
                return (l, c);
            }
            if l + 1 >= n {
                return (l, ch.len().saturating_sub(1));
            }
            l += 1;
            c = 0;
            ch = self.line_text(l).chars().collect();
            if ch.is_empty() {
                return (l, 0);
            }
        }
    }

    fn word_back(&self, mut l: usize, mut c: usize) -> (usize, usize) {
        let mut ch: Vec<char> = self.line_text(l).chars().collect();
        loop {
            if c == 0 {
                if l == 0 {
                    return (0, 0);
                }
                l -= 1;
                ch = self.line_text(l).chars().collect();
                c = ch.len();
                if c == 0 {
                    return (l, 0);
                }
                continue;
            }
            c -= 1;
            if class(ch[c]) != 0 {
                break;
            }
        }
        let k = class(ch[c]);
        while c > 0 && class(ch[c - 1]) == k {
            c -= 1;
        }
        (l, c)
    }

    // --- visual-line ---

    fn vis_range(&self) -> (usize, usize) {
        (
            self.vim.anchor.min(self.vim.line),
            self.vim.anchor.max(self.vim.line),
        )
    }

    /// Select whole lines `lo..=hi` (end of `hi`, without its newline).
    fn select_lines(&mut self, lo: usize, hi: usize) {
        self.goto(lo, 0);
        for _ in lo..hi {
            self.ed(Cmd::Move(Motion::Down, true));
        }
        self.ed(Cmd::Move(Motion::End, true));
    }

    fn vis_select(&mut self) {
        let (lo, hi) = self.vis_range();
        self.select_lines(lo, hi);
    }

    fn leave_visual(&mut self, line: usize) {
        self.vim.mode = Mode::Normal;
        let l = line.min(self.last_line());
        self.goto(l, 0);
    }

    fn visual_key(&mut self, k: KeyEvent) {
        if let Some(p) = self.vim.pending.take() {
            if p == 'g' && k.code == KeyCode::Char('g') {
                self.vim.line = 0;
                self.vis_select();
            }
            return;
        }
        let last = self.last_line();
        let n = self.nlines();
        match k.code {
            KeyCode::Esc | KeyCode::Char('v' | 'V') => {
                let l = self.vim.line;
                self.leave_visual(l);
            }
            KeyCode::Char('j') | KeyCode::Down => {
                self.vim.line = (self.vim.line + 1).min(last);
                self.vis_select();
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.vim.line = self.vim.line.saturating_sub(1);
                self.vis_select();
            }
            KeyCode::Char('G') => {
                self.vim.line = last;
                self.vis_select();
            }
            KeyCode::Char('g') => self.vim.pending = Some('g'),
            KeyCode::Char('y') => {
                let (lo, hi) = self.vis_range();
                self.vim.reg = self.lines_text(lo, hi);
                self.vim.reg_lines = true;
                self.leave_visual(lo);
            }
            KeyCode::Char('d' | 'x') => {
                if !self.writable() {
                    return;
                }
                let (lo, hi) = self.vis_range();
                self.vim.reg = self.lines_text(lo, hi);
                self.vim.reg_lines = true;
                if hi + 1 >= n && lo > 0 {
                    // Take the newline before the block instead of the one after it.
                    let len = self.llen(lo - 1);
                    self.goto(lo - 1, len);
                    for _ in lo..=hi {
                        self.ed(Cmd::Move(Motion::Down, true));
                    }
                    self.ed(Cmd::Move(Motion::End, true));
                } else {
                    self.select_lines(lo, hi);
                    if hi + 1 < n {
                        self.ed(Cmd::Move(Motion::Right, true));
                    }
                }
                self.ed(Cmd::Cut);
                self.leave_visual(lo);
            }
            _ => {}
        }
    }

    fn lines_text(&self, lo: usize, hi: usize) -> String {
        (lo..=hi).map(|l| self.line_text(l) + "\n").collect()
    }

    // --- bottom bar: search and commands ---

    fn bar_key(&mut self, k: KeyEvent) {
        let Some(bar) = &mut self.vim.bar else { return };
        let mut live = None;
        match k.code {
            KeyCode::Esc => {
                let kind = bar.kind;
                self.vim.bar = None;
                if kind == '/' {
                    self.ed(Cmd::Find(FindCmd::Close));
                }
                return;
            }
            KeyCode::Enter => {
                let Bar { kind, text } = self.vim.bar.take().unwrap_or(Bar {
                    kind: ':',
                    text: String::new(),
                });
                if kind == ':' {
                    self.exec_command(&text);
                } else {
                    if !text.is_empty() {
                        self.vim.last_search = text;
                    }
                    self.search_jump(true);
                }
                return;
            }
            KeyCode::Backspace => {
                if bar.text.pop().is_none() {
                    return self.bar_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
                }
                live = Some(bar.text.clone());
            }
            KeyCode::Char(c) if !k.modifiers.contains(KeyModifiers::CONTROL) => {
                bar.text.push(c);
                live = Some(bar.text.clone());
            }
            KeyCode::Tab => {
                bar.text.push('\t');
                live = Some(bar.text.clone());
            }
            _ => {}
        }
        if let (Some(t), Some('/')) = (live, self.vim.bar.as_ref().map(|b| b.kind)) {
            self.ed(Cmd::Find(FindCmd::Query(t)));
        }
    }

    /// Jump to the next (`fwd`) or previous match of the last search, wrapping.
    fn search_jump(&mut self, fwd: bool) {
        let q = self.vim.last_search.clone();
        if q.is_empty() {
            self.msg = "no previous search".into();
            return;
        }
        let Some(b) = self.current() else { return };
        let buf = b.editor.buffer();
        let head = b.editor.sel().head;
        let m = find_all(buf, &q);
        let hit = if fwd {
            m.iter().find(|(s, _)| *s > head).or(m.first())
        } else {
            m.iter().rev().find(|(s, _)| *s < head).or(m.last())
        };
        let Some(&(s, _)): Option<&(Pos, Pos)> = hit else {
            self.msg = format!("pattern not found: {q}");
            return;
        };
        let col = buf.line(s.line)[..s.col].chars().count();
        self.goto(s.line, col);
        self.ed(Cmd::Find(FindCmd::Query(q)));
    }

    /// Run one `:` command line (without the colon).
    pub fn exec_command(&mut self, line: &str) {
        let line = line.trim();
        if let Some(cmd) = line.strip_prefix('!') {
            return self.run_shell(cmd);
        }
        let (name, arg) = line
            .split_once(char::is_whitespace)
            .map_or((line, ""), |(a, b)| (a, b.trim()));
        match name {
            "" => {}
            "w" | "w!" => {
                self.save(name == "w!");
            }
            "q" => self.cmd_quit(false),
            "q!" => self.cmd_quit(true),
            "wq" | "x" | "wq!" | "x!" => {
                if self.save(name.ends_with('!')) && self.current().is_none_or(|b| !b.dirty()) {
                    self.cmd_quit(false);
                }
            }
            "e" if arg.is_empty() => self.msg = ":e needs a path".into(),
            "e" => {
                let p = self.root.join(arg);
                let p = p.canonicalize().unwrap_or(p);
                self.open_file(&p);
            }
            _ => self.msg = format!("unknown command: {name}"),
        }
    }

    fn cmd_quit(&mut self, force: bool) {
        if !force && self.current().is_some_and(|b| b.dirty()) {
            return self.msg = "unsaved changes, :q! to discard".into();
        }
        self.session_store();
        if self.bufs.len() > 1 {
            self.bufs.remove(self.cur);
            self.cur = self.cur.min(self.bufs.len() - 1);
            self.reset_modal();
        } else {
            self.shutdown();
        }
    }
}
