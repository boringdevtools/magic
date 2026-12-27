//! Whole-line commands and replace. Each call is one undo step and a no-op when read-only.

use super::{Editor, Outcome};
use crate::pos::{Pos, Sel};

impl Editor {
    /// Lines the selection touches (the caret's line without one).
    pub fn selected_lines(&self) -> (usize, usize) {
        self.line_range()
    }

    fn block(&self, lo: usize, hi: usize) -> String {
        self.buf.lines()[lo..=hi].join("\n")
    }

    fn line_end(&self, l: usize) -> Pos {
        Pos::new(l, self.buf.line(l).len())
    }

    /// Replace `a..b` and put the selection at `sel`, as one undo step.
    fn swap_in(&mut self, a: Pos, b: Pos, text: &str, sel: Sel, now: u64) -> Outcome {
        self.begin_group();
        let out = self.replace_range(a, b, text, now);
        if out.changed.text {
            self.set_sel(sel);
        }
        self.end_group();
        out
    }

    /// Move the selected lines one line down or up; the selection goes along.
    pub fn move_lines(&mut self, down: bool, now: u64) -> Outcome {
        let (lo, hi) = self.line_range();
        if (down && hi + 1 >= self.buf.line_count()) || (!down && lo == 0) {
            return Outcome::default();
        }
        let sel = self.sel;
        let shift = |p: Pos| Pos::new(if down { p.line + 1 } else { p.line - 1 }, p.col);
        let sel = Sel {
            anchor: shift(sel.anchor),
            head: shift(sel.head),
        };
        let block = self.block(lo, hi);
        let (a, b, text) = if down {
            let next = self.buf.line(hi + 1);
            (lo, hi + 1, format!("{next}\n{block}"))
        } else {
            let prev = self.buf.line(lo - 1);
            (lo - 1, hi, format!("{block}\n{prev}"))
        };
        self.swap_in(Pos::new(a, 0), self.line_end(b), &text, sel, now)
    }

    /// Put a copy of the selected lines below them; the selection moves to the copy.
    pub fn duplicate_lines(&mut self, now: u64) -> Outcome {
        let (lo, hi) = self.line_range();
        let n = hi - lo + 1;
        let sel = Sel {
            anchor: Pos::new(self.sel.anchor.line + n, self.sel.anchor.col),
            head: Pos::new(self.sel.head.line + n, self.sel.head.col),
        };
        let text = format!("\n{}", self.block(lo, hi));
        let at = self.line_end(hi);
        self.swap_in(at, at, &text, sel, now)
    }

    /// Delete the selected lines; the caret stays in its column of the line that follows.
    pub fn delete_lines(&mut self, now: u64) -> Outcome {
        let (lo, hi) = self.line_range();
        let (a, b, line) = if hi + 1 < self.buf.line_count() {
            (Pos::new(lo, 0), Pos::new(hi + 1, 0), lo)
        } else if lo > 0 {
            (self.line_end(lo - 1), self.line_end(hi), lo - 1)
        } else {
            (Pos::new(0, 0), self.line_end(hi), 0)
        };
        let sel = Sel::caret(Pos::new(line, self.sel.head.col));
        self.swap_in(a, b, "", sel, now)
    }

    /// Comment the selected lines with `open` (and `close`, for languages without line comments),
    /// or uncomment them if all of them are. Blank lines are left alone.
    pub fn toggle_comment(&mut self, open: &str, close: &str, now: u64) -> Outcome {
        let (lo, hi) = self.line_range();
        let lines = &self.buf.lines()[lo..=hi];
        let indent = |l: &str| l.len() - l.trim_start().len();
        let full = || lines.iter().filter(|l| !l.trim().is_empty());
        let Some(col) = full().map(|l| indent(l)).min() else {
            return Outcome::default();
        };
        let on =
            |l: &str| l.trim_start().starts_with(open) && l.trim_end().ends_with(close.trim_end());
        let off = full().all(|l| on(l));
        // (line, change of its column, from which column on)
        let mut moved: Vec<(usize, usize, isize)> = Vec::new();
        let text: Vec<String> = lines
            .iter()
            .enumerate()
            .map(|(i, l)| {
                if l.trim().is_empty() {
                    return l.clone();
                }
                if off {
                    let at = indent(l);
                    let rest = &l[at + open.len()..];
                    let cut = open.len() + usize::from(rest.starts_with(' '));
                    let mut body = &l[at + cut..];
                    if !close.is_empty() {
                        body = body.trim_end();
                        body = body.strip_suffix(close.trim()).unwrap_or(body);
                        body = body.strip_suffix(' ').unwrap_or(body);
                    }
                    moved.push((lo + i, at, -(cut as isize)));
                    format!("{}{body}", &l[..at])
                } else {
                    moved.push((lo + i, col, open.len() as isize + 1));
                    let tail = if close.is_empty() { "" } else { " " };
                    format!("{}{open} {}{tail}{close}", &l[..col], &l[col..])
                }
            })
            .collect();
        let fix = |p: Pos| match moved.iter().find(|m| m.0 == p.line) {
            Some(&(_, from, d)) if p.col >= from => {
                Pos::new(p.line, p.col.saturating_add_signed(d).max(from))
            }
            _ => p,
        };
        let sel = Sel {
            anchor: fix(self.sel.anchor),
            head: fix(self.sel.head),
        };
        self.swap_in(
            Pos::new(lo, 0),
            self.line_end(hi),
            &text.join("\n"),
            sel,
            now,
        )
    }

    /// Replace the current match of the open find bar and step to the next one after it.
    pub fn replace_match(&mut self, text: &str, now: u64) -> Outcome {
        let hit = self
            .find
            .as_mut()
            .and_then(|f| f.current.and_then(|i| f.matches(&self.buf).get(i).copied()));
        let Some((a, b)) = hit else {
            return Outcome::default();
        };
        let out = self.replace_range(a, b, text, now);
        if out.changed.text {
            let from = self.sel.head;
            let next = self.find.as_mut().and_then(|f| {
                f.current = f.first_from(&self.buf, from);
                f.current
            });
            self.reveal_match(next);
        }
        out
    }

    /// Replace every match of the open find bar; how many.
    pub fn replace_matches(&mut self, text: &str, now: u64) -> (usize, Outcome) {
        let Some(f) = &mut self.find else {
            return (0, Outcome::default());
        };
        let hits = f.matches(&self.buf).to_vec();
        let (Some(first), Some(last)) = (hits.first(), hits.last()) else {
            return (0, Outcome::default());
        };
        // One edit from the first match to the last: thousands of matches stay one splice.
        let (a, b) = (first.0, last.1);
        let mut new = String::new();
        let mut at = a;
        for (s, e) in &hits {
            new.push_str(&self.buf.slice(at, *s));
            new.push_str(text);
            at = *e;
        }
        let sel = self.sel;
        self.begin_group();
        let out = self.replace_range(a, b, &new, now);
        self.set_sel(Sel::caret(sel.head));
        self.end_group();
        (if out.changed.text { hits.len() } else { 0 }, out)
    }
}

#[cfg(test)]
mod tests {
    use crate::{Cmd, Editor, FindCmd, Motion, Options, Pos, Sel};

    fn ed(text: &str, sel: ((usize, usize), (usize, usize))) -> Editor {
        let mut e = Editor::new(text, Options::default());
        e.set_sel(Sel {
            anchor: Pos::new(sel.0.0, sel.0.1),
            head: Pos::new(sel.1.0, sel.1.1),
        });
        e
    }

    fn at(e: &Editor) -> ((usize, usize), (usize, usize)) {
        let s = e.sel();
        ((s.anchor.line, s.anchor.col), (s.head.line, s.head.col))
    }

    type Case<'a> = (
        &'a str,
        ((usize, usize), (usize, usize)),
        fn(&mut Editor),
        &'a str,
        ((usize, usize), (usize, usize)),
    );

    #[test]
    fn line_commands_table() {
        let c = |l, c| ((l, c), (l, c));
        let cases: &[Case] = &[
            (
                "a\nbb\nc",
                c(0, 1),
                |e| drop(e.move_lines(true, 0)),
                "bb\na\nc",
                c(1, 1),
            ),
            (
                "a\nbb\nc",
                c(2, 1),
                |e| drop(e.move_lines(true, 0)),
                "a\nbb\nc",
                c(2, 1),
            ),
            (
                "a\nbb\nc",
                c(1, 2),
                |e| drop(e.move_lines(false, 0)),
                "bb\na\nc",
                c(0, 2),
            ),
            (
                "a\nbb\nc",
                c(0, 0),
                |e| drop(e.move_lines(false, 0)),
                "a\nbb\nc",
                c(0, 0),
            ),
            // A block, with the selection ending at the start of the line after it.
            (
                "a\nb\nc\nd",
                ((0, 0), (2, 0)),
                |e| drop(e.move_lines(true, 0)),
                "c\na\nb\nd",
                ((1, 0), (3, 0)),
            ),
            (
                "a\nb",
                c(0, 1),
                |e| drop(e.duplicate_lines(0)),
                "a\na\nb",
                c(1, 1),
            ),
            (
                "a\nb",
                c(1, 0),
                |e| drop(e.duplicate_lines(0)),
                "a\nb\nb",
                c(2, 0),
            ),
            (
                "a\nb\nc",
                ((0, 0), (1, 1)),
                |e| drop(e.duplicate_lines(0)),
                "a\nb\na\nb\nc",
                ((2, 0), (3, 1)),
            ),
            (
                "abc\nbcd\nc",
                c(1, 2),
                |e| drop(e.delete_lines(0)),
                "abc\nc",
                c(1, 1),
            ),
            (
                "abc\nbcd",
                c(1, 2),
                |e| drop(e.delete_lines(0)),
                "abc",
                c(0, 2),
            ),
            ("abc", c(0, 2), |e| drop(e.delete_lines(0)), "", c(0, 0)),
            (
                "  a\n\n    b",
                ((0, 0), (2, 5)),
                |e| drop(e.toggle_comment("//", "", 0)),
                "  // a\n\n  //   b",
                ((0, 0), (2, 8)),
            ),
            (
                "  // a\n\n  //   b",
                ((0, 5), (2, 8)),
                |e| drop(e.toggle_comment("//", "", 0)),
                "  a\n\n    b",
                ((0, 2), (2, 5)),
            ),
            (
                "# a\nb",
                ((0, 0), (1, 1)),
                |e| drop(e.toggle_comment("#", "", 0)),
                "# # a\n# b",
                ((0, 2), (1, 3)),
            ),
            (
                "p",
                c(0, 1),
                |e| drop(e.toggle_comment("<!--", "-->", 0)),
                "<!-- p -->",
                c(0, 6),
            ),
            (
                "<!-- p -->",
                c(0, 6),
                |e| drop(e.toggle_comment("<!--", "-->", 0)),
                "p",
                c(0, 1),
            ),
            (
                "\n",
                c(0, 0),
                |e| drop(e.toggle_comment("#", "", 0)),
                "\n",
                c(0, 0),
            ),
        ];
        for (i, (text, sel, f, want, sel2)) in cases.iter().enumerate() {
            let mut e = ed(text, *sel);
            f(&mut e);
            assert_eq!((e.text().as_str(), at(&e)), (*want, *sel2), "case {i}");
            // One undo step brings text and selection back.
            if text != want {
                e.command(Cmd::Undo, 0);
                assert_eq!((e.text().as_str(), at(&e)), (*text, *sel), "undo {i}");
            }
            let mut e = ed(text, *sel);
            e.set_read_only(true);
            f(&mut e);
            assert_eq!(e.text(), *text, "read-only {i}");
        }
    }

    fn find(e: &mut Editor, q: &str) {
        e.command(Cmd::Find(FindCmd::Open), 0);
        e.command(Cmd::Find(FindCmd::Query(q.into())), 0);
    }

    #[test]
    fn replace_one_steps_past_the_new_text() {
        let mut e = ed("ab ab\nab", ((0, 0), (0, 0)));
        assert!(!e.replace_match("x", 0).changed.any(), "no find bar");
        find(&mut e, "ab");
        // The new text holds the query: the next match is after it, not in it.
        assert!(e.replace_match("abab", 0).changed.text);
        assert_eq!(e.text(), "abab ab\nab");
        e.replace_match("x", 0);
        e.replace_match("y", 0);
        assert_eq!(e.text(), "abab x\ny");
        for _ in 0..3 {
            e.command(Cmd::Undo, 0);
        }
        assert_eq!(e.text(), "ab ab\nab");
    }

    #[test]
    fn replace_all_is_one_step() {
        let mut e = ed("a-b\n-\nc", ((2, 1), (2, 1)));
        find(&mut e, "-");
        assert_eq!(e.replace_matches("+-+", 0).0, 2);
        assert_eq!(e.text(), "a+-+b\n+-+\nc");
        assert_eq!(at(&e).1, (2, 1));
        e.command(Cmd::Undo, 0);
        assert_eq!(e.text(), "a-b\n-\nc");
        find(&mut e, "zz");
        assert_eq!(e.replace_matches("q", 0).0, 0);
        e.command(Cmd::Find(FindCmd::Close), 0);
        assert_eq!(e.replace_matches("q", 0).0, 0);
    }

    #[test]
    fn a_larger_limit_can_be_set() {
        let big = "x".repeat(crate::MAX_TEXT);
        let mut e = Editor::new(&big, Options::default());
        e.command(Cmd::Insert("y".into()), 0);
        assert_eq!(e.text().len(), big.len(), "refused at the default limit");
        e.set_max_text(big.len() + 1);
        e.command(Cmd::Move(Motion::DocEnd, false), 0);
        e.command(Cmd::Insert("y".into()), 0);
        assert_eq!(e.text().len(), big.len() + 1);
    }
}
