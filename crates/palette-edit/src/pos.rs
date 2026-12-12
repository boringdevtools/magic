//! Positions and selections, plus grapheme-boundary helpers. Owner: E1.1.

use unicode_segmentation::GraphemeCursor;

/// A position in the buffer: `col` is a byte offset into the line, always on a grapheme
/// boundary.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Pos {
    pub line: usize,
    pub col: usize,
}

impl Pos {
    pub const fn new(line: usize, col: usize) -> Pos {
        Pos { line, col }
    }
}

/// A selection; `anchor == head` is a plain caret. `head` is where the caret is drawn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Sel {
    pub anchor: Pos,
    pub head: Pos,
}

impl Sel {
    pub const fn caret(p: Pos) -> Sel {
        Sel { anchor: p, head: p }
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    /// `(start, end)` in document order.
    pub fn ordered(&self) -> (Pos, Pos) {
        if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }
}

/// Largest grapheme boundary `<= col` (`col` is clamped to the string first).
pub fn snap(s: &str, col: usize) -> usize {
    let mut col = col.min(s.len());
    while !s.is_char_boundary(col) {
        col -= 1;
    }
    let mut c = GraphemeCursor::new(col, s.len(), true);
    if c.is_boundary(s, 0).unwrap_or(true) {
        col
    } else {
        c.prev_boundary(s, 0).ok().flatten().unwrap_or(0)
    }
}

/// The grapheme boundary before `col` (`0` at the start).
pub fn prev_boundary(s: &str, col: usize) -> usize {
    let col = snap(s, col);
    let mut c = GraphemeCursor::new(col, s.len(), true);
    c.prev_boundary(s, 0).ok().flatten().unwrap_or(0)
}

/// The grapheme boundary after `col` (`s.len()` at the end).
pub fn next_boundary(s: &str, col: usize) -> usize {
    let col = snap(s, col);
    let mut c = GraphemeCursor::new(col, s.len(), true);
    c.next_boundary(s, 0).ok().flatten().unwrap_or(s.len())
}
