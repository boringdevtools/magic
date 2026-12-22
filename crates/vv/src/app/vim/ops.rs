//! Operators over ranges, registers, paste and the single-key edits.

use super::motion::{self, Kind, Motion, TextRange};
use super::parse::{Mv, What};
use crate::app::App;
use palette_edit::pos::{next_boundary, prev_boundary};
use palette_edit::{MAX_TEXT, Pos};

/// `p` moved past the char at it.
pub(super) fn past(s: &str, col: usize) -> usize {
    next_boundary(s, col)
}

/// Byte column of the first non-blank (the last char of a blank line).
pub(super) fn first_non_blank(s: &str) -> usize {
    let col = s.len() - s.trim_start().len();
    if col < s.len() {
        col
    } else {
        prev_boundary(s, s.len())
    }
}

fn toggle(c: char) -> String {
    if c.is_lowercase() {
        c.to_uppercase().collect()
    } else {
        c.to_lowercase().collect()
    }
}

impl App {
    /// Every yank and delete goes through here. Yanks (and `"+`) also copy to the clipboard.
    pub(super) fn set_register(&mut self, text: String, linewise: bool, is_yank: bool) {
        if is_yank || self.vim.clip {
            self.clipboard.copy(&text);
        }
        self.vim.reg = text;
        self.vim.reg_lines = linewise;
    }

    /// Every paste reads through here: `(text, linewise)`.
    pub(super) fn register(&mut self) -> (String, bool) {
        if self.vim.clip {
            let text = self.clipboard.paste().unwrap_or_default();
            if text.is_empty() {
                self.msg = "clipboard is empty or unavailable".into();
            }
            let linewise = text.ends_with('\n');
            return (text, linewise);
        }
        (self.vim.reg.clone(), self.vim.reg_lines)
    }

    pub(super) fn lines_range(&self, a: usize, b: usize) -> TextRange {
        let last = self.last_line();
        let (lo, hi) = (a.min(b).min(last), a.max(b).min(last));
        TextRange {
            start: Pos::new(lo, 0),
            end: Pos::new(hi, self.line(hi).len()),
            linewise: true,
        }
    }

    pub(super) fn operator(&mut self, op: char, what: What, count: Option<usize>) {
        let p = self.cursor();
        let range = match what {
            // Vim refuses a count that has to move down from the last line.
            What::Lines if count.is_some_and(|n| n > 1) && p.line == self.last_line() => None,
            What::Lines => {
                let to = p.line.saturating_add(count.unwrap_or(1) - 1);
                Some(self.lines_range(p.line, to))
            }
            What::Obj(o, around) => {
                motion::text_object(self.lines(), p, o, around, count.unwrap_or(1))
            }
            What::Move(m) => self.motion_range(op, m, count, p),
        };
        if let Some(r) = range {
            self.operate(op, r, 1);
        } else if op == 'c' && matches!(what, What::Move(Mv::To(Motion::Left | Motion::Right))) {
            // Vim: `ch`, `cl` with nowhere to go still insert.
            self.start_insert(1, None, None);
        }
    }

    fn motion_range(
        &mut self,
        op: char,
        m: Mv,
        count: Option<usize>,
        from: Pos,
    ) -> Option<TextRange> {
        let t = match m {
            Mv::To(Motion::Word { big }) if op == 'c' => {
                motion::cw_target(self.lines(), from, count, big)?
            }
            Mv::To(Motion::Word { big }) if op == 'd' || op == 'y' => {
                motion::dw_target(self.lines(), from, count, big)?
            }
            m => match self.target(m, count, from) {
                Some(t) => t,
                // On the buffer's last char `de` still takes it.
                None if matches!(m, Mv::To(Motion::End { .. })) && self.on_last_char(from) => {
                    motion::Target {
                        pos: from,
                        kind: Kind::CharInclusive,
                    }
                }
                None => return None,
            },
        };
        let (a, mut b) = (from.min(t.pos), from.max(t.pos));
        match t.kind {
            Kind::Linewise => return Some(self.lines_range(a.line, b.line)),
            Kind::CharInclusive => b.col = past(self.line(b.line), b.col),
            // Vim: an exclusive motion ending in column 0 stops at the previous line's end,
            // and takes whole lines when it began in the indent.
            Kind::CharExclusive if b.col == 0 && b.line > a.line => {
                let line = b.line - 1;
                b = Pos::new(line, self.line(line).len());
                if a.col <= first_non_blank(self.line(a.line)) {
                    return Some(self.lines_range(a.line, b.line));
                }
            }
            Kind::CharExclusive => {}
        }
        // Vim: a multi-line delete from the indent to a line's end takes whole lines.
        if op == 'd' && b.line > a.line {
            let head = self.line(a.line);
            if a.col <= head.len() - head.trim_start().len()
                && self.line(b.line)[b.col..].trim().is_empty()
            {
                return Some(self.lines_range(a.line, b.line));
            }
        }
        Some(TextRange {
            start: a,
            end: b,
            linewise: false,
        })
    }

    fn on_last_char(&self, p: Pos) -> bool {
        let s = self.line(p.line);
        p.line == self.last_line() && !s.is_empty() && p.col == prev_boundary(s, s.len())
    }

    fn range_text(&self, r: TextRange) -> String {
        if r.linewise {
            (r.start.line..=r.end.line)
                .map(|l| format!("{}\n", self.line(l)))
                .collect()
        } else {
            self.current()
                .map_or_else(String::new, |b| b.editor.buffer().slice(r.start, r.end))
        }
    }

    fn yank(&mut self, r: TextRange, is_yank: bool) {
        let text = self.range_text(r);
        if !text.is_empty() {
            self.set_register(text, r.linewise, is_yank);
        }
    }

    /// Apply `d c y > < u U ~` to a range; `levels` of indent for `>` `<`.
    pub(super) fn operate(&mut self, op: char, r: TextRange, levels: usize) {
        let (lo, hi) = (r.start.line, r.end.line);
        match op {
            'y' => {
                self.yank(r, true);
                let p = self.cursor();
                if !r.linewise {
                    self.set_cursor(r.start);
                } else if lo < p.line {
                    let s = self.line(lo);
                    let col = palette_edit::pos::snap(s, p.col);
                    self.set_cursor(Pos::new(lo, col));
                }
            }
            'd' => {
                self.yank(r, false);
                self.delete_range(r);
            }
            'c' => {
                self.yank(r, false);
                if r.linewise {
                    let s = self.line(lo);
                    let indent = s[..s.len() - s.trim_start().len()].to_string();
                    self.replace(r.start, r.end, &indent);
                    self.start_insert(1, None, Some(lo));
                } else {
                    self.replace(r.start, r.end, "");
                    self.set_cursor(r.start);
                    self.start_insert(1, None, None);
                }
            }
            '>' | '<' => self.shift(lo, hi, op == '>', levels),
            _ => {
                let f: fn(char) -> String = match op {
                    'u' => |c| c.to_lowercase().collect(),
                    'U' => |c| c.to_uppercase().collect(),
                    _ => toggle,
                };
                let end = if r.linewise {
                    Pos::new(hi, self.line(hi).len())
                } else {
                    r.end
                };
                let old = self
                    .current()
                    .map_or_else(String::new, |b| b.editor.buffer().slice(r.start, end));
                let new: String = old.chars().map(f).collect();
                self.replace(r.start, end, &new);
                self.set_cursor(r.start);
            }
        }
    }

    pub(super) fn delete_range(&mut self, r: TextRange) {
        if !r.linewise {
            self.replace(r.start, r.end, "");
            return self.set_cursor(r.start);
        }
        let (lo, hi) = (r.start.line, r.end.line);
        if hi + 1 < self.raw_lines() {
            self.replace(r.start, Pos::new(hi + 1, 0), "");
        } else if lo > 0 {
            // Take the newline before the block instead of the one after it.
            let above = Pos::new(lo - 1, self.line(lo - 1).len());
            self.replace(above, r.end, "");
        } else {
            self.replace(r.start, r.end, "");
        }
        let l = lo.min(self.last_line());
        let col = first_non_blank(self.line(l));
        self.set_cursor(Pos::new(l, col));
    }

    fn shift(&mut self, lo: usize, hi: usize, right: bool, levels: usize) {
        let unit = self
            .current()
            .map_or_else(String::new, |b| b.indent.clone());
        let width = if unit == "\t" { 4 } else { unit.len() };
        for l in lo..=hi {
            let s = self.line(l);
            if right {
                if !s.is_empty() {
                    let add = unit.repeat(levels.min(100));
                    self.replace(Pos::new(l, 0), Pos::new(l, 0), &add);
                }
            } else {
                let mut cut = 0;
                for _ in 0..levels.min(100) {
                    let rest = &s[cut..];
                    cut += if rest.starts_with('\t') {
                        1
                    } else {
                        rest.bytes().take(width).take_while(|&b| b == b' ').count()
                    };
                }
                if cut > 0 {
                    self.replace(Pos::new(l, 0), Pos::new(l, cut), "");
                }
            }
        }
        let col = first_non_blank(self.line(lo));
        self.set_cursor(Pos::new(lo, col));
    }

    /// The register `count` times; None when empty or past the editor's size cap.
    pub(super) fn register_times(&mut self, count: usize) -> Option<(String, bool)> {
        let (text, linewise) = self.register();
        let fits = !text.is_empty() && text.len().saturating_mul(count) <= MAX_TEXT;
        fits.then(|| (text.repeat(count), linewise))
    }

    pub(super) fn put(&mut self, before: bool, count: usize) {
        let Some((text, linewise)) = self.register_times(count) else {
            return;
        };
        let p = self.cursor();
        if linewise {
            let l = if before { p.line } else { p.line + 1 };
            if l < self.raw_lines() {
                self.replace(Pos::new(l, 0), Pos::new(l, 0), &text);
            } else {
                let end = Pos::new(p.line, self.line(p.line).len());
                let body = text.strip_suffix('\n').unwrap_or(&text);
                self.replace(end, end, &format!("\n{body}"));
            }
            let col = first_non_blank(self.line(l));
            return self.set_cursor(Pos::new(l, col));
        }
        let col = if before {
            p.col
        } else {
            past(self.line(p.line), p.col)
        };
        let at = Pos::new(p.line, col);
        self.replace(at, at, &text);
        if text.contains('\n') {
            self.set_cursor(at);
        } else {
            let last = text.chars().next_back().map_or(0, char::len_utf8);
            self.set_cursor(Pos::new(at.line, col + text.len() - last));
        }
    }

    /// End column of the `n` graphemes from the caret, and how many there are.
    fn chars_ahead(&self, n: usize) -> (usize, usize) {
        let p = self.cursor();
        let s = self.line(p.line);
        let (mut end, mut found) = (p.col, 0);
        while found < n && end < s.len() {
            end = next_boundary(s, end);
            found += 1;
        }
        (end, found)
    }

    pub(super) fn replace_chars(&mut self, c: char, n: usize) {
        let p = self.cursor();
        let (end, found) = self.chars_ahead(n);
        if found < n {
            return;
        }
        let end = Pos::new(p.line, end);
        if c == '\n' {
            self.replace(p, end, "");
            self.set_cursor(p);
            return self.break_line();
        }
        let text = c.to_string().repeat(n);
        self.replace(p, end, &text);
        self.set_cursor(Pos::new(p.line, p.col + text.len() - c.len_utf8()));
    }

    pub(super) fn toggle_case(&mut self, n: usize) {
        let p = self.cursor();
        let end = Pos::new(p.line, self.chars_ahead(n).0);
        let new: String = self.line(p.line)[p.col..end.col]
            .chars()
            .map(toggle)
            .collect();
        let after = Pos::new(p.line, p.col + new.len());
        self.replace(p, end, &new);
        self.set_cursor(after);
    }

    /// `J`: join `n` lines (at least two).
    pub(super) fn join(&mut self, n: usize) {
        let l = self.cursor().line;
        let hi = l.saturating_add(n.max(2) - 1).min(self.last_line());
        if hi <= l {
            return;
        }
        let mut out = self.line(l).to_string();
        let keep = out.len();
        let mut at = keep;
        for i in l + 1..=hi {
            let rest = self.line(i).trim_start();
            let space = !(out.is_empty()
                || out.ends_with([' ', '\t'])
                || rest.is_empty()
                || rest.starts_with(')'));
            at = out.len();
            if space {
                out.push(' ');
            }
            out.push_str(rest);
        }
        let end = Pos::new(hi, self.line(hi).len());
        self.replace(Pos::new(l, keep), end, &out[keep..]);
        self.set_cursor(Pos::new(l, at));
    }
}
