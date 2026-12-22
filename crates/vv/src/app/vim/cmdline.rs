//! The bottom bar: `/` search, `*`/`#`, and `:` commands.

use super::Bar;
use crate::app::App;
use palette_edit::find::find_all;
use palette_edit::{Cmd, FindCmd, Pos};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// `s..e` of `line` is not glued to more word chars.
fn alone(line: &str, s: usize, e: usize) -> bool {
    !line[..s].chars().next_back().is_some_and(is_word)
        && !line[e..].chars().next().is_some_and(is_word)
}

impl App {
    pub(in crate::app) fn bar_paste(&mut self, s: &str) {
        let Some(bar) = &mut self.vim.bar else { return };
        bar.text.push_str(s);
        if bar.kind == '/' {
            let t = bar.text.clone();
            self.ed(Cmd::Find(FindCmd::Query(t)));
        }
    }

    pub(super) fn bar_key(&mut self, k: KeyEvent) {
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
                    self.vim.whole = false;
                    self.vim.back = false;
                    self.search_jump(true, 1);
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

    /// `*` / `#`: search the word at or after the caret.
    pub(super) fn search_word(&mut self, back: bool, count: usize) {
        let p = self.point();
        let line = self.line(p.line);
        let at = |i: usize| line[i..].chars().next();
        let has_word = line[p.col..].chars().any(is_word);
        let part = |c: char| {
            if has_word {
                is_word(c)
            } else {
                !c.is_whitespace()
            }
        };
        let Some((skip, _)) = line[p.col..].char_indices().find(|&(_, c)| part(c)) else {
            self.msg = "no word under cursor".into();
            return;
        };
        let mut s = p.col + skip;
        while line[..s].chars().next_back().is_some_and(part) {
            s = palette_edit::pos::prev_boundary(line, s);
        }
        let mut e = s;
        while let Some(c) = at(e).filter(|&c| part(c)) {
            e += c.len_utf8();
        }
        self.vim.last_search = line[s..e].to_string();
        self.vim.whole = has_word;
        self.vim.back = back;
        if self.visual_head().is_none() {
            self.record_jump();
        }
        // From the word's start, so `#` leaves the current word.
        self.move_point(Pos::new(p.line, s));
        self.seek(true, count, false);
    }

    /// Jump `count` matches in the search direction (`same`) or against it, wrapping.
    pub(super) fn search_jump(&mut self, same: bool, count: usize) {
        self.seek(same, count, self.visual_head().is_none());
    }

    fn seek(&mut self, same: bool, count: usize, record: bool) {
        let q = self.vim.last_search.clone();
        if q.is_empty() {
            self.msg = "no previous search".into();
            return;
        }
        let Some(b) = self.current() else { return };
        let buf = b.editor.buffer();
        let head = self.point();
        let mut m = find_all(buf, &q);
        if self.vim.whole {
            m.retain(|(s, e)| {
                let l = buf.line(s.line);
                l[s.col..e.col] == q && alone(l, s.col, e.col)
            });
        }
        if m.is_empty() {
            self.msg = format!("pattern not found: {q}");
            return;
        }
        let n = m.len();
        let i = if same != self.vim.back {
            m.partition_point(|(s, _)| *s <= head) + (count - 1) % n
        } else {
            m.partition_point(|(s, _)| *s < head) + n - 1 - (count - 1) % n
        };
        let s = m[i % n].0;
        if record {
            self.record_jump();
        }
        self.move_point(s);
        self.ed(Cmd::Find(FindCmd::Query(q)));
    }

    /// Run one `:` command line (without the colon).
    pub fn exec_command(&mut self, line: &str) {
        // A shell command, taken as typed (no range, no other parsing).
        if let Some(cmd) = line.trim().strip_prefix('!') {
            return self.run_shell(cmd);
        }
        if self.ex_range(line.trim_start()) {
            return;
        }
        let line = line.trim();
        let (name, arg) = line
            .split_once(char::is_whitespace)
            .map_or((line, ""), |(a, b)| (a, b.trim()));
        match name {
            "" => {}
            "noh" | "nohlsearch" => self.ed(Cmd::Find(FindCmd::Close)),
            "set" => self.ex_set(arg),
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
