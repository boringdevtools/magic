//! Line buffer: `Vec<String>`, `\n` only (CRLF normalised on load, flag kept for save), revision
//! counter. Owner: E1.1.

use crate::pos::Pos;

/// Replace the text in `start..end` with `text`. [`Buffer::apply`] returns the inverse edit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Edit {
    pub start: Pos,
    pub end: Pos,
    pub text: String,
}

impl Edit {
    pub fn insert(at: Pos, text: &str) -> Edit {
        Edit {
            start: at,
            end: at,
            text: text.to_string(),
        }
    }

    pub fn delete(start: Pos, end: Pos) -> Edit {
        Edit {
            start,
            end,
            text: String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Buffer {
    lines: Vec<String>,
    rev: u64,
    crlf: bool,
}

impl Default for Buffer {
    fn default() -> Self {
        Buffer {
            lines: vec![String::new()],
            rev: 0,
            crlf: false,
        }
    }
}

impl Buffer {
    /// Load text (CRLF → LF, remembered for [`Buffer::text_for_save`]). Revision 0.
    pub fn from_text(text: &str) -> Buffer {
        Buffer {
            lines: split_lines(text),
            rev: 0,
            crlf: text.contains("\r\n"),
        }
    }

    /// The whole text, `\n` line ends.
    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    /// The whole text with the line ends it was loaded with.
    pub fn text_for_save(&self) -> String {
        self.lines.join(if self.crlf { "\r\n" } else { "\n" })
    }

    /// Replace everything; counts as one edit (revision +1).
    pub fn set_text(&mut self, text: &str) {
        self.crlf = text.contains("\r\n");
        self.lines = split_lines(text);
        self.rev += 1;
    }

    /// +1 per applied edit.
    pub fn rev(&self) -> u64 {
        self.rev
    }

    pub fn crlf(&self) -> bool {
        self.crlf
    }

    /// Always ≥ 1.
    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    /// Line `i` without its line end (`""` past the end).
    pub fn line(&self, i: usize) -> &str {
        self.lines.get(i).map_or("", String::as_str)
    }

    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    /// Bytes of [`Buffer::text`].
    pub fn len_bytes(&self) -> usize {
        self.lines.iter().map(String::len).sum::<usize>() + self.lines.len() - 1
    }

    /// Apply `e` (positions clamped to the buffer and to grapheme boundaries), revision +1;
    /// returns the inverse edit (its `end` is the end of the inserted text).
    pub fn apply(&mut self, e: Edit) -> Edit {
        self.apply_with(e, true)
    }

    /// Like [`Buffer::apply`] but positions are only clamped to char boundaries, so an inverse
    /// edit (undo/redo) lands exactly even inside a grapheme cluster.
    pub(crate) fn apply_exact(&mut self, e: Edit) -> Edit {
        self.apply_with(e, false)
    }

    fn apply_with(&mut self, e: Edit, snap: bool) -> Edit {
        let fix = |b: &Buffer, p: Pos| if snap { b.clamp(p) } else { b.clamp_chars(p) };
        let (mut s, mut en) = (fix(self, e.start), fix(self, e.end));
        if en < s {
            std::mem::swap(&mut s, &mut en);
        }
        let removed = self.slice_exact(s, en);
        let text = normalize(&e.text);
        let pieces: Vec<&str> = text.split('\n').collect();
        let n = pieces.len();
        let last = pieces[n - 1];
        let end = if n == 1 {
            Pos::new(s.line, s.col + last.len())
        } else {
            Pos::new(s.line + n - 1, last.len())
        };
        let head = &self.lines[s.line][..s.col];
        let tail = &self.lines[en.line][en.col..];
        let mut new_lines: Vec<String> = Vec::with_capacity(n);
        for (i, p) in pieces.iter().enumerate() {
            let mut l = String::with_capacity(p.len() + head.len() + tail.len());
            if i == 0 {
                l.push_str(head);
            }
            l.push_str(p);
            if i == n - 1 {
                l.push_str(tail);
            }
            new_lines.push(l);
        }
        self.lines.splice(s.line..=en.line, new_lines);
        self.rev += 1;
        Edit {
            start: s,
            end,
            text: removed,
        }
    }

    /// `p` clamped to the buffer and snapped to a grapheme boundary.
    pub fn clamp(&self, p: Pos) -> Pos {
        let line = p.line.min(self.lines.len() - 1);
        Pos::new(line, crate::pos::snap(&self.lines[line], p.col))
    }

    fn clamp_chars(&self, p: Pos) -> Pos {
        let line = p.line.min(self.lines.len() - 1);
        let l = &self.lines[line];
        let mut col = p.col.min(l.len());
        while !l.is_char_boundary(col) {
            col -= 1;
        }
        Pos::new(line, col)
    }

    /// End of the buffer.
    pub fn end(&self) -> Pos {
        let line = self.lines.len() - 1;
        Pos::new(line, self.lines[line].len())
    }

    /// The text in `a..b` (clamped, `\n` between lines).
    pub fn slice(&self, a: Pos, b: Pos) -> String {
        self.slice_exact(self.clamp(a), self.clamp(b))
    }

    fn slice_exact(&self, a: Pos, b: Pos) -> String {
        if b <= a {
            return String::new();
        }
        if a.line == b.line {
            return self.lines[a.line][a.col..b.col].to_string();
        }
        let mut out = String::from(&self.lines[a.line][a.col..]);
        for l in &self.lines[a.line + 1..b.line] {
            out.push('\n');
            out.push_str(l);
        }
        out.push('\n');
        out.push_str(&self.lines[b.line][..b.col]);
        out
    }
}

fn normalize(text: &str) -> String {
    if text.contains('\r') {
        text.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        text.to_string()
    }
}

fn split_lines(text: &str) -> Vec<String> {
    normalize(text).split('\n').map(str::to_string).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(l: usize, c: usize) -> Pos {
        Pos::new(l, c)
    }

    #[test]
    fn buffer_load_crlf_and_save() {
        let b = Buffer::from_text("a\r\nb\r\n");
        assert_eq!(b.lines(), ["a", "b", ""]);
        assert!(b.crlf());
        assert_eq!(b.text(), "a\nb\n");
        assert_eq!(b.text_for_save(), "a\r\nb\r\n");
        assert_eq!(b.len_bytes(), 4);
        let b = Buffer::from_text("");
        assert_eq!((b.line_count(), b.rev(), b.line(5)), (1, 0, ""));
        assert_eq!(Buffer::from_text("a\rb").lines(), ["a", "b"]);
    }

    #[test]
    fn buffer_apply_table() {
        let cases: &[(&str, Edit, &str, Pos, Pos)] = &[
            ("abc", Edit::insert(p(0, 1), "X"), "aXbc", p(0, 1), p(0, 2)),
            (
                "abc",
                Edit::insert(p(0, 3), "\nd"),
                "abc\nd",
                p(0, 3),
                p(1, 1),
            ),
            (
                "a\nb\nc",
                Edit::delete(p(0, 1), p(2, 0)),
                "ac",
                p(0, 1),
                p(0, 1),
            ),
            (
                "a\nb",
                Edit::delete(p(0, 1), p(1, 0)),
                "ab",
                p(0, 1),
                p(0, 1),
            ),
            ("abc", Edit::insert(p(9, 9), "z"), "abcz", p(0, 3), p(0, 4)),
            (
                "abc",
                Edit::insert(p(0, 0), "x\r\ny"),
                "x\nyabc",
                p(0, 0),
                p(1, 1),
            ),
            (
                "abc",
                Edit {
                    start: p(0, 1),
                    end: p(0, 2),
                    text: "1\n2\n3".into(),
                },
                "a1\n2\n3c",
                p(0, 1),
                p(2, 1),
            ),
            (
                "abcd",
                Edit::delete(p(0, 3), p(0, 1)),
                "ad",
                p(0, 1),
                p(0, 1),
            ),
        ];
        for (init, e, want, is, ie) in cases {
            let mut b = Buffer::from_text(init);
            let inv = b.apply(e.clone());
            assert_eq!(b.text(), *want, "{init:?} {e:?}");
            assert_eq!((inv.start, inv.end), (*is, *ie), "{init:?} {e:?}");
            assert_eq!(b.rev(), 1);
            b.apply(inv);
            assert_eq!(b.text(), *init, "round trip {init:?}");
            assert_eq!(b.rev(), 2);
        }
    }

    #[test]
    fn buffer_grapheme_clamp() {
        let fam = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
        let s = format!("a{fam}e\u{301}b");
        let mut b = Buffer::from_text(&s);
        assert_eq!(b.clamp(p(0, 1 + 4)), p(0, 1));
        let after_fam = 1 + fam.len();
        assert_eq!(b.clamp(p(0, after_fam + 1)), p(0, after_fam));
        let inv = b.apply(Edit::delete(p(0, 1 + 3), p(0, after_fam + 1)));
        assert_eq!(b.text(), "ae\u{301}b", "whole graphemes deleted");
        b.apply(inv);
        assert_eq!(b.text(), s);
    }

    #[test]
    fn buffer_exact_inverse_inside_cluster() {
        let mut b = Buffer::from_text("xe");
        let inv = b.apply(Edit::insert(p(0, 2), "\u{301}"));
        assert_eq!(inv.end, p(0, 4));
        let redo = b.apply_exact(inv);
        assert_eq!(b.text(), "xe");
        assert_eq!(redo.text, "\u{301}");
    }

    #[test]
    fn buffer_set_text_and_slice() {
        let mut b = Buffer::from_text("a\nb");
        b.set_text("x\r\ny\r\nz");
        assert_eq!((b.rev(), b.line_count(), b.crlf()), (1, 3, true));
        assert_eq!(b.slice(p(0, 0), p(2, 1)), "x\ny\nz");
        assert_eq!(b.slice(p(1, 0), p(1, 0)), "");
        assert_eq!(b.end(), p(2, 1));
    }

    #[test]
    fn buffer_boundaries() {
        use crate::pos::{next_boundary, prev_boundary, snap};
        let s = "ae\u{301}\u{4e2d}x";
        assert_eq!(next_boundary(s, 0), 1);
        assert_eq!(next_boundary(s, 1), 4);
        assert_eq!(prev_boundary(s, 4), 1);
        assert_eq!(prev_boundary(s, 0), 0);
        assert_eq!(next_boundary(s, s.len()), s.len());
        assert_eq!(snap(s, 3), 1);
        assert_eq!(snap(s, 99), s.len());
    }
}
