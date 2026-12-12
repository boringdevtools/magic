//! Word classes and word motions. Owner: E1.2.

use crate::buffer::Buffer;
use crate::pos::Pos;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    Space,
    Word,
    Cjk,
    Punct,
}

fn class(c: char) -> Class {
    let u = c as u32;
    if c.is_whitespace() {
        Class::Space
    } else if matches!(u, 0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF)
    {
        Class::Cjk
    } else if c.is_alphanumeric() || c == '_' {
        Class::Word
    } else {
        Class::Punct
    }
}

/// Start of the previous word on the line; at column 0 the end of the previous line.
pub fn word_left(buf: &Buffer, p: Pos) -> Pos {
    let line = buf.line(p.line);
    if p.col == 0 {
        return if p.line > 0 {
            Pos::new(p.line - 1, buf.line(p.line - 1).len())
        } else {
            p
        };
    }
    let mut it = line[..p.col].char_indices().rev().peekable();
    while it.next_if(|&(_, c)| class(c) == Class::Space).is_some() {}
    let mut col = it.peek().map_or(0, |&(i, c)| i + c.len_utf8());
    if let Some(&(_, c0)) = it.peek() {
        let k = class(c0);
        while let Some(&(i, c)) = it.peek() {
            if class(c) != k {
                break;
            }
            col = i;
            it.next();
        }
    }
    Pos::new(p.line, col)
}

/// Start of the next word on the line; at the line end the start of the next line.
pub fn word_right(buf: &Buffer, p: Pos) -> Pos {
    let line = buf.line(p.line);
    if p.col >= line.len() {
        return if p.line + 1 < buf.line_count() {
            Pos::new(p.line + 1, 0)
        } else {
            p
        };
    }
    let mut it = line[p.col..].char_indices().peekable();
    if let Some(&(_, c0)) = it.peek() {
        let k = class(c0);
        if k != Class::Space {
            while it.next_if(|&(_, c)| class(c) == k).is_some() {}
        }
    }
    while it.next_if(|&(_, c)| class(c) == Class::Space).is_some() {}
    Pos::new(
        p.line,
        p.col + it.peek().map_or(line.len() - p.col, |&(i, _)| i),
    )
}

/// The run of one class around `col` (double click).
pub fn word_at(line: &str, col: usize) -> (usize, usize) {
    let col = col.min(line.len());
    let probe = line[col..]
        .chars()
        .next()
        .or_else(|| line[..col].chars().next_back());
    let Some(c0) = probe else { return (col, col) };
    let k = class(c0);
    let mut s = col;
    if col == line.len() {
        s = col - c0.len_utf8();
    }
    let mut e = s;
    for (i, c) in line[s..].char_indices() {
        if class(c) != k {
            break;
        }
        e = s + i + c.len_utf8();
    }
    for (i, c) in line[..s].char_indices().rev() {
        if class(c) != k {
            break;
        }
        s = i;
    }
    (s, e)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(f: fn(&Buffer, Pos) -> Pos, text: &str, from: (usize, usize)) -> (usize, usize) {
        let p = f(&Buffer::from_text(text), Pos::new(from.0, from.1));
        (p.line, p.col)
    }

    #[test]
    fn word_motion_table() {
        let t = "foo.bar  baz_1 中文x";
        let rights = [0, 3, 4, 9, 15, 21];
        let mut p = (0, 0);
        for want in &rights[1..] {
            p = run(word_right, t, p);
            assert_eq!(p, (0, *want), "right");
        }
        for want in rights[..rights.len() - 1].iter().rev() {
            p = run(word_left, t, p);
            assert_eq!(p, (0, *want), "left");
        }
        assert_eq!(run(word_right, "a b\nc", (0, 3)), (1, 0));
        assert_eq!(run(word_left, "a b\nc", (1, 0)), (0, 3));
        assert_eq!(run(word_left, "  ab", (0, 2)), (0, 0));
        assert_eq!(run(word_right, "ab", (0, 2)), (0, 2));
        assert_eq!(run(word_left, "ab", (0, 0)), (0, 0));
        assert_eq!(run(word_left, "a, b", (0, 4)), (0, 3));
        assert_eq!(run(word_left, "a, b", (0, 3)), (0, 1));
    }

    #[test]
    fn word_at_table() {
        assert_eq!(word_at("foo bar", 5), (4, 7));
        assert_eq!(word_at("foo bar", 7), (4, 7));
        assert_eq!(word_at("foo  bar", 4), (3, 5));
        assert_eq!(word_at("a.b", 1), (1, 2));
        assert_eq!(word_at("", 0), (0, 0));
        assert_eq!(word_at("中文x", 0), (0, 6));
    }
}
