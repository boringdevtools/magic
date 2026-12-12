//! Caret motions over graphemes and visual rows (sticky column). Owner: E1.2.

use crate::buffer::Buffer;
use crate::pos::{Pos, next_boundary, prev_boundary};
use crate::wrap::Layout;

pub fn left(buf: &Buffer, p: Pos) -> Pos {
    if p.col > 0 {
        Pos::new(p.line, prev_boundary(buf.line(p.line), p.col))
    } else if p.line > 0 {
        Pos::new(p.line - 1, buf.line(p.line - 1).len())
    } else {
        p
    }
}

pub fn right(buf: &Buffer, p: Pos) -> Pos {
    let l = buf.line(p.line);
    if p.col < l.len() {
        Pos::new(p.line, next_boundary(l, p.col))
    } else if p.line + 1 < buf.line_count() {
        Pos::new(p.line + 1, 0)
    } else {
        p
    }
}

/// `delta` visual rows down (negative: up) keeping display cell `cell`. Past the first row: the
/// document start; past the last: the document end.
pub fn vertical(buf: &Buffer, lay: &mut Layout, p: Pos, delta: isize, cell: usize) -> Pos {
    let (row, _) = lay.locate_pos(buf, p);
    let total = lay.total_rows(buf);
    let target = row as isize + delta;
    if target < 0 {
        Pos::new(0, 0)
    } else if target as usize >= total {
        buf.end()
    } else {
        lay.pos_at(buf, target as usize, cell)
    }
}

/// Start of the visual row, or of the line when already there.
pub fn home(buf: &Buffer, lay: &mut Layout, p: Pos) -> Pos {
    let (s, _) = lay.row_ends(buf, p);
    if s == p { Pos::new(p.line, 0) } else { s }
}

/// End of the visual row, or of the line when already there.
pub fn end(buf: &Buffer, lay: &mut Layout, p: Pos) -> Pos {
    let (_, e) = lay.row_ends(buf, p);
    if e == p {
        Pos::new(p.line, buf.line(p.line).len())
    } else {
        e
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn motion_horizontal() {
        let b = Buffer::from_text("a\u{1F468}\u{200D}\u{1F469}\nb");
        assert_eq!(right(&b, Pos::new(0, 1)), Pos::new(0, 12));
        assert_eq!(right(&b, Pos::new(0, 12)), Pos::new(1, 0));
        assert_eq!(left(&b, Pos::new(1, 0)), Pos::new(0, 12));
        assert_eq!(left(&b, Pos::new(0, 12)), Pos::new(0, 1));
        assert_eq!(left(&b, Pos::new(0, 0)), Pos::new(0, 0));
        assert_eq!(right(&b, Pos::new(1, 1)), Pos::new(1, 1));
    }

    #[test]
    fn motion_vertical_and_home_end() {
        let b = Buffer::from_text("abcdefgh\n\nxy");
        let mut l = Layout::new(4, true);
        // rows: abcd | efgh | "" | xy
        assert_eq!(vertical(&b, &mut l, Pos::new(0, 2), 1, 2), Pos::new(0, 6));
        assert_eq!(vertical(&b, &mut l, Pos::new(0, 6), 1, 2), Pos::new(1, 0));
        assert_eq!(vertical(&b, &mut l, Pos::new(1, 0), 1, 2), Pos::new(2, 2));
        assert_eq!(vertical(&b, &mut l, Pos::new(2, 1), 1, 1), Pos::new(2, 2));
        assert_eq!(vertical(&b, &mut l, Pos::new(0, 2), -1, 2), Pos::new(0, 0));
        assert_eq!(vertical(&b, &mut l, Pos::new(0, 6), -1, 2), Pos::new(0, 2));
        assert_eq!(home(&b, &mut l, Pos::new(0, 6)), Pos::new(0, 4));
        assert_eq!(home(&b, &mut l, Pos::new(0, 4)), Pos::new(0, 0));
        assert_eq!(end(&b, &mut l, Pos::new(0, 1)), Pos::new(0, 3));
        assert_eq!(end(&b, &mut l, Pos::new(0, 3)), Pos::new(0, 8));
    }
}
