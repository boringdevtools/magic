//! Soft wrap by display cells: per-line break cache, prefix sums of visual rows, and the
//! position <-> (row, cell) maps. Tabs are [`TAB_CELLS`] cells, wide chars 2, breaks fall after
//! spaces, a word longer than a row is hard-broken. Owner: E1.3.

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::TAB_CELLS;
use crate::buffer::Buffer;
use crate::pos::{Pos, prev_boundary};

/// Display cells of one grapheme.
pub fn grapheme_cells(g: &str) -> usize {
    if g == "\t" {
        TAB_CELLS
    } else {
        UnicodeWidthStr::width(g).max(1)
    }
}

/// Display cells of `s`.
pub fn str_cells(s: &str) -> usize {
    s.graphemes(true).map(grapheme_cells).sum()
}

/// Byte offsets where continuation rows of `line` start (empty = one row).
pub fn breaks(line: &str, cols: usize) -> Vec<u32> {
    let cols = cols.max(1);
    if line.len() <= cols && !line.contains('\t') {
        return Vec::new();
    }
    let mut out = Vec::new();
    let (mut row_start, mut cell) = (0usize, 0usize);
    let mut last_break: Option<(usize, usize)> = None;
    for (i, g) in line.grapheme_indices(true) {
        let w = grapheme_cells(g);
        while cell + w > cols && i > row_start {
            let (b, carried) = match last_break {
                Some((b, c)) if b > row_start => (b, cell - c),
                _ => (i, 0),
            };
            out.push(b as u32);
            row_start = b;
            cell = carried;
            last_break = None;
        }
        cell += w;
        if g == " " || g == "\t" {
            last_break = Some((i + g.len(), cell));
        }
    }
    out
}

/// Cells from `start` to `col` in `line`.
pub fn cells_between(line: &str, start: usize, col: usize) -> usize {
    str_cells(&line[start..col.max(start).min(line.len())])
}

/// Byte column in `line[start..end]` under display cell `cell` (the grapheme containing it);
/// past the end: `end`, or for a wrapped (`!last`) row the start of its last grapheme.
pub fn col_at_cell(line: &str, start: usize, end: usize, cell: usize, last: bool) -> usize {
    let mut acc = 0;
    let mut prev = start;
    for (i, g) in line[start..end].grapheme_indices(true) {
        let w = grapheme_cells(g);
        if cell < acc + w {
            return start + i;
        }
        acc += w;
        prev = start + i;
    }
    if last { end } else { prev }
}

#[derive(Debug, Clone)]
pub struct Layout {
    cols: usize,
    wrap: bool,
    lines: Vec<Option<Vec<u32>>>,
    /// `prefix[i]` = visual rows before line `i`; len = lines + 1.
    prefix: Vec<usize>,
    ok: bool,
}

impl Layout {
    pub fn new(cols: usize, wrap: bool) -> Layout {
        Layout {
            cols: cols.max(1),
            wrap,
            lines: Vec::new(),
            prefix: Vec::new(),
            ok: false,
        }
    }

    /// New width / wrap mode: drop every cached line.
    pub fn reset(&mut self, cols: usize, wrap: bool) {
        self.cols = cols.max(1);
        self.wrap = wrap;
        self.lines.clear();
        self.ok = false;
    }

    /// Lines `start..start+old` were replaced by `new` lines.
    pub fn splice(&mut self, start: usize, old: usize, new: usize) {
        if start + old <= self.lines.len() {
            self.lines
                .splice(start..start + old, (0..new).map(|_| None));
        } else {
            self.lines.clear();
        }
        self.ok = false;
    }

    fn ensure(&mut self, buf: &Buffer) {
        let n = buf.line_count();
        if self.lines.len() != n {
            self.lines.clear();
            self.lines.resize(n, None);
            self.ok = false;
        }
        if self.ok {
            return;
        }
        self.prefix.clear();
        self.prefix.reserve(n + 1);
        let mut sum = 0;
        for (i, slot) in self.lines.iter_mut().enumerate() {
            self.prefix.push(sum);
            let b = slot.get_or_insert_with(|| {
                if self.wrap {
                    breaks(buf.line(i), self.cols)
                } else {
                    Vec::new()
                }
            });
            sum += b.len() + 1;
        }
        self.prefix.push(sum);
        self.ok = true;
    }

    /// Visual rows in the whole buffer.
    pub fn total_rows(&mut self, buf: &Buffer) -> usize {
        self.ensure(buf);
        *self.prefix.last().unwrap_or(&1)
    }

    /// Global visual row of the first row of `line`.
    pub fn first_row(&mut self, buf: &Buffer, line: usize) -> usize {
        self.ensure(buf);
        self.prefix[line.min(self.lines.len() - 1)]
    }

    pub fn line_rows(&mut self, buf: &Buffer, line: usize) -> usize {
        self.ensure(buf);
        self.lines[line.min(self.lines.len() - 1)]
            .as_ref()
            .map_or(1, |b| b.len() + 1)
    }

    /// Global row -> `(line, row within the line)`, clamped.
    pub fn locate(&mut self, buf: &Buffer, row: usize) -> (usize, usize) {
        self.ensure(buf);
        let row = row.min(self.prefix[self.lines.len()] - 1);
        let line = self.prefix.partition_point(|&p| p <= row) - 1;
        (line, row - self.prefix[line])
    }

    /// Byte range of row `r` of `line`.
    pub fn row_span(&mut self, buf: &Buffer, line: usize, r: usize) -> (usize, usize) {
        self.ensure(buf);
        let line = line.min(self.lines.len() - 1);
        let b = self.lines[line].as_deref().unwrap_or(&[]);
        let s = if r == 0 { 0 } else { b[r - 1] as usize };
        let e = b.get(r).map_or(buf.line(line).len(), |&x| x as usize);
        (s, e)
    }

    /// `(global row, cell within row)` of `p`.
    pub fn locate_pos(&mut self, buf: &Buffer, p: Pos) -> (usize, usize) {
        self.ensure(buf);
        let p = buf.clamp(p);
        let b = self.lines[p.line].as_deref().unwrap_or(&[]);
        let r = b.partition_point(|&x| x as usize <= p.col);
        let start = if r == 0 { 0 } else { b[r - 1] as usize };
        (
            self.prefix[p.line] + r,
            cells_between(buf.line(p.line), start, p.col),
        )
    }

    /// Position under `(global row, cell)`.
    pub fn pos_at(&mut self, buf: &Buffer, row: usize, cell: usize) -> Pos {
        let (line, r) = self.locate(buf, row);
        let (s, e) = self.row_span(buf, line, r);
        let last = r + 1 == self.line_rows(buf, line);
        Pos::new(line, col_at_cell(buf.line(line), s, e, cell, last))
    }

    /// Start of the visual row holding `p` and its end (for non-last rows: the start of the
    /// row's last grapheme, so the caret stays on the row).
    pub fn row_ends(&mut self, buf: &Buffer, p: Pos) -> (Pos, Pos) {
        let (row, _) = self.locate_pos(buf, p);
        let (line, r) = self.locate(buf, row);
        let (s, e) = self.row_span(buf, line, r);
        let last = r + 1 == self.line_rows(buf, line);
        let end = if last {
            e
        } else {
            prev_boundary(buf.line(line), e).max(s)
        };
        (Pos::new(line, s), Pos::new(line, end))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_break_table() {
        let cases: &[(&str, usize, &[u32])] = &[
            ("hello", 10, &[]),
            ("hello world", 8, &[6]),
            ("aaaaaaaaaa", 4, &[4, 8]),
            ("ab cd ef", 3, &[3, 6]),
            ("中中中", 4, &[6]),
            ("中中中", 1, &[3, 6]),
            ("\tab", 5, &[1]),
            ("a\tb", 4, &[1, 2]),
            ("abc def ghijklmnop", 8, &[8, 16]),
            ("e\u{301}e\u{301}e\u{301}", 2, &[6]),
            ("", 4, &[]),
        ];
        for (s, cols, want) in cases {
            assert_eq!(breaks(s, *cols), *want, "{s:?} @{cols}");
        }
    }

    fn lay(text: &str, cols: usize) -> (Buffer, Layout) {
        (Buffer::from_text(text), Layout::new(cols, true))
    }

    #[test]
    fn wrap_prefix_and_locate() {
        let (b, mut l) = lay("abcdef\n\nxy zw", 4);
        // "abcdef" -> 2 rows, "" -> 1, "xy zw" -> 2
        assert_eq!(l.total_rows(&b), 5);
        assert_eq!(l.first_row(&b, 2), 3);
        assert_eq!(l.locate(&b, 1), (0, 1));
        assert_eq!(l.locate(&b, 99), (2, 1));
        assert_eq!(l.row_span(&b, 0, 1), (4, 6));
        assert_eq!(l.locate_pos(&b, Pos::new(0, 4)), (1, 0));
        assert_eq!(l.locate_pos(&b, Pos::new(0, 6)), (1, 2));
        assert_eq!(l.pos_at(&b, 1, 1), Pos::new(0, 5));
        assert_eq!(l.pos_at(&b, 1, 50), Pos::new(0, 6));
        assert_eq!(
            l.pos_at(&b, 0, 50),
            Pos::new(0, 3),
            "wrapped row stays on the row"
        );
        let (s, e) = l.row_ends(&b, Pos::new(0, 1));
        assert_eq!((s, e), (Pos::new(0, 0), Pos::new(0, 3)));
    }

    #[test]
    fn wrap_splice_and_reset() {
        let (mut b, mut l) = lay("aaaaaaaa\nb", 4);
        assert_eq!(l.total_rows(&b), 3);
        b.apply(crate::Edit::insert(Pos::new(1, 1), "\nccccccccc"));
        l.splice(1, 1, 2);
        assert_eq!(l.total_rows(&b), 6);
        l.reset(100, true);
        assert_eq!(l.total_rows(&b), 3);
        l.reset(4, false);
        assert_eq!(l.total_rows(&b), 3);
        assert_eq!(l.line_rows(&b, 0), 1);
    }

    #[test]
    fn wrap_cells() {
        assert_eq!(str_cells("a中\t"), 1 + 2 + 4);
        assert_eq!(col_at_cell("a中b", 0, 5, 2, true), 1);
        assert_eq!(col_at_cell("a中b", 0, 5, 9, true), 5);
        assert_eq!(cells_between("a中b", 1, 4), 2);
    }
}
