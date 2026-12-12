//! `layout(...) -> Frame` (prompt, buffer, hint, rows below), `paint(&Frame, &Frame) -> String` (diff).
//! Frame coordinates are relative to the first prompt row; the terminal cursor is at `Frame::cursor`.
use crate::prompt::PromptText;
use std::fmt::Write;
use unicode_width::UnicodeWidthChar;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Style {
    #[default]
    Plain,
    Dim,
    Rev,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Row {
    pub prefix: String, // raw text, may hold SGR (prompt)
    pub prefix_w: u16,
    pub cells: Vec<(char, Style)>,
    pub soft: bool, // continues the row above (soft wrap)
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Frame {
    pub rows: Vec<Row>,
    pub cursor: (u16, u16), // row, col
    pub width: u16,
}

pub fn char_w(c: char) -> u16 {
    c.width().unwrap_or(0) as u16
}

impl Row {
    fn new(prefix: &str, prefix_w: u16) -> Row {
        Row {
            prefix: prefix.into(),
            prefix_w,
            cells: Vec::new(),
            soft: false,
        }
    }

    pub fn width(&self) -> u16 {
        self.prefix_w + self.cells.iter().map(|c| char_w(c.0)).sum::<u16>()
    }
}

/// Display width of text with CSI/OSC escapes skipped.
pub fn visible_width(s: &str) -> u16 {
    let (mut w, mut it) = (0, s.chars().peekable());
    while let Some(c) = it.next() {
        if c != '\x1b' {
            w += char_w(c);
        } else if it.next_if_eq(&'[').is_some() {
            while it.next().is_some_and(|c| !('@'..='~').contains(&c)) {}
        } else if it.next_if_eq(&']').is_some() {
            while let Some(c) = it.next() {
                if c == '\x07' || (c == '\x1b' && it.next_if_eq(&'\\').is_some()) {
                    break;
                }
            }
        }
    }
    w
}

/// Lay out prompt, buffer `text` (cursor = byte index), `hint` (dim, after the text when the cursor
/// is at the end, cut at the row end) and `below` rows (menu or search status) for `width` columns.
/// Lines after a newline in the buffer start with `> `.
pub fn layout(
    prompt: &PromptText,
    text: &str,
    cursor: usize,
    hint: &str,
    below: &[(String, Style)],
    width: u16,
) -> Frame {
    let w = width.max(2);
    let (last, above) = prompt
        .lines
        .split_last()
        .map_or(("", &[][..]), |(l, a)| (l, a));
    let mut rows: Vec<Row> = above
        .iter()
        .map(|l| Row::new(l, visible_width(l).min(w)))
        .collect();
    let mut row = Row::new(last, prompt.width_last);
    let mut cur = None;
    for (i, c) in text.char_indices() {
        if c == '\n' {
            if i == cursor {
                cur = Some((rows.len(), row.width().min(w - 1)));
            }
            rows.push(std::mem::replace(&mut row, Row::new("> ", 2)));
            continue;
        }
        let c = match c {
            '\t' => ' ',
            c if c.is_control() => '?',
            c => c,
        };
        if row.width() + char_w(c) > w {
            rows.push(std::mem::take(&mut row));
            row.soft = true;
        }
        if i == cursor {
            cur = Some((rows.len(), row.width()));
        }
        row.cells.push((c, Style::Plain));
    }
    if cursor >= text.len() {
        if row.width() >= w {
            rows.push(std::mem::take(&mut row));
            row.soft = true;
        }
        cur = Some((rows.len(), row.width()));
        for c in hint.chars().take_while(|c| !c.is_control()) {
            if row.width() + char_w(c) > w {
                break;
            }
            row.cells.push((c, Style::Dim));
        }
    }
    rows.push(row);
    for (s, st) in below {
        let mut r = Row::default();
        for c in s.chars().filter(|c| !c.is_control()) {
            if r.width() + char_w(c) > w {
                break;
            }
            r.cells.push((c, *st));
        }
        rows.push(r);
    }
    let (r, c) = cur.unwrap_or((0, 0));
    Frame {
        rows,
        cursor: (r as u16, c),
        width: w,
    }
}

/// Rows between the first frame row and the cursor after a reflowing terminal re-wrapped the
/// frame `f` (drawn at its own width) at `width` columns: soft-wrapped rows join their line.
pub fn rows_above(f: &Frame, width: u16) -> u16 {
    let w = width.max(1);
    let r = (f.cursor.0 as usize).min(f.rows.len());
    let start = (0..=r)
        .rev()
        .find(|&i| f.rows.get(i).is_none_or(|row| !row.soft))
        .unwrap_or(0);
    let mut above = 0;
    let mut line = 0;
    for (i, row) in f.rows[..start].iter().enumerate() {
        line += row.width();
        if f.rows.get(i + 1).is_none_or(|n| !n.soft) {
            above += line.div_ceil(w).max(1);
            line = 0;
        }
    }
    let before: u16 = f.rows[start..r].iter().map(Row::width).sum();
    above + (before + f.cursor.1) / w
}

struct Pen {
    out: String,
    row: u16,
    col: u16,
    have: u16, // rows that exist on the screen (from the first frame row)
}

impl Pen {
    fn csi(&mut self, n: u16, f: char) {
        if n > 0 {
            let _ = write!(self.out, "\x1b[{n}{f}");
        }
    }

    fn goto(&mut self, r: u16, c: u16) {
        if r > self.row {
            let down = r.min(self.have - 1).saturating_sub(self.row);
            self.csi(down, 'B');
            self.row += down;
        } else {
            self.csi(self.row - r, 'A');
            self.row = r;
        }
        while self.row < r {
            self.out.push_str("\r\n");
            (self.row, self.col) = (self.row + 1, 0);
        }
        self.have = self.have.max(r + 1);
        if c == 0 && self.col != 0 {
            self.out.push('\r');
        } else if c > self.col {
            self.csi(c - self.col, 'C');
        } else {
            self.csi(self.col - c, 'D');
        }
        self.col = c;
    }
}

fn sgr(s: Style) -> &'static str {
    match s {
        Style::Plain => "\x1b[0m",
        Style::Dim => "\x1b[2m",
        Style::Rev => "\x1b[7m",
    }
}

/// Bytes that turn the screen showing `prev` into `next` (rows that did not change are skipped,
/// a changed row is written from its first changed cell).
pub fn paint(prev: &Frame, next: &Frame) -> String {
    let w = next.width;
    let mut p = Pen {
        out: String::new(),
        row: prev.cursor.0,
        col: prev.cursor.1,
        have: (prev.rows.len() as u16).max(prev.cursor.0 + 1),
    };
    for (i, new) in next.rows.iter().enumerate() {
        let old = prev.rows.get(i);
        if old == Some(new) {
            continue;
        }
        let i = i as u16;
        let same_prefix = old.filter(|o| o.prefix == new.prefix && o.prefix_w == new.prefix_w);
        let (col, from) = match same_prefix {
            Some(o) => {
                let k = o.cells.iter().zip(&new.cells).take_while(|(a, b)| a == b);
                let k = k.count();
                let cw: u16 = new.cells[..k].iter().map(|c| char_w(c.0)).sum();
                (new.prefix_w + cw, k)
            }
            None => (0, 0),
        };
        p.goto(i, col);
        if same_prefix.is_none() {
            p.out.push_str(&new.prefix);
        }
        let mut style = Style::Plain;
        for &(c, st) in &new.cells[from..] {
            if st != style {
                p.out.push_str(sgr(st));
                style = st;
            }
            p.out.push(c);
        }
        if style != Style::Plain {
            p.out.push_str(sgr(Style::Plain));
        }
        let end = new.width();
        p.col = end.min(w - 1);
        if old.is_some_and(|o| o.width() > end) {
            p.out.push_str("\x1b[K");
        }
    }
    let n = next.rows.len() as u16;
    if p.have > n {
        p.goto(n, 0);
        p.out.push_str("\x1b[J");
    }
    p.goto(next.cursor.0, next.cursor.1);
    p.out
}

#[cfg(test)]
#[path = "../../tests/it/vt.rs"]
mod vt;

#[cfg(test)]
mod tests {
    use super::*;
    use vt::Screen;

    fn pr(s: &str) -> PromptText {
        PromptText {
            lines: vec![s.into()],
            width_last: visible_width(s),
        }
    }

    fn show(frames: &[&Frame], rows: usize) -> Screen {
        let mut s = Screen::new(rows, frames[0].width as usize);
        let mut prev = Frame::default();
        for f in frames {
            s.feed(paint(&prev, f).as_bytes());
            prev = (*f).clone();
        }
        s
    }

    #[test]
    fn render_wraps_and_places_cursor() {
        let text = "x".repeat(30);
        let f = layout(&pr("❯ "), &text, 30, "", &[], 20);
        assert_eq!(f.rows.len(), 2);
        assert_eq!(f.cursor, (1, 12));
        let s = show(&[&f], 4);
        assert_eq!(s.rows()[0], format!("❯ {}", "x".repeat(18)));
        assert_eq!(s.rows()[1], "x".repeat(12));
        assert_eq!(s.cursor(), (1, 12));
        // exactly full row: cursor on the next row
        let f = layout(&pr("❯ "), &"x".repeat(18), 18, "", &[], 20);
        assert_eq!((f.rows.len(), f.cursor), (2, (1, 0)));
        assert_eq!(show(&[&f], 4).cursor(), (1, 0));
    }

    #[test]
    fn render_wide_char_at_last_col() {
        let text = format!("{}中b", "a".repeat(17));
        let f = layout(&pr("❯ "), &text, text.len(), "", &[], 20);
        let s = show(&[&f], 4);
        assert_eq!(s.rows()[0], format!("❯ {}", "a".repeat(17)));
        assert_eq!(s.rows()[1], "中b");
        assert_eq!(s.cursor(), (1, 3));
    }

    #[test]
    fn render_hint_dim_and_cut() {
        let f = layout(&pr("❯ "), "git p", 5, &"ush origin main".repeat(3), &[], 20);
        let out = paint(&Frame::default(), &f);
        assert!(out.contains("\x1b[2mush"), "{out:?}");
        let s = show(&[&f], 3);
        assert_eq!(s.rows()[0], "❯ git push origin ma");
        assert_eq!(s.rows()[1], "");
        assert_eq!(s.cursor(), (0, 7));
        // cursor inside the text: no hint
        let f = layout(&pr("❯ "), "git p", 2, "ush", &[], 20);
        assert_eq!(f.rows[0].cells.len(), 5);
    }

    #[test]
    fn render_multi_row_buffer() {
        let text = "echo \"a\nb\"";
        let f = layout(&pr("❯ "), text, text.len(), "", &[], 20);
        let s = show(&[&f], 3);
        assert_eq!(s.rows()[..2], ["❯ echo \"a", "> b\""]);
        assert_eq!(s.cursor(), (1, 4));
        let f2 = layout(&pr("❯ "), text, 3, "", &[], 20);
        assert_eq!(show(&[&f, &f2], 3).cursor(), (0, 5));
    }

    #[test]
    fn render_paint_insert_is_small() {
        let a = layout(&pr("msh❯ "), "echo h", 6, "", &[], 40);
        let b = layout(&pr("msh❯ "), "echo hi", 7, "", &[], 40);
        let out = paint(&a, &b);
        assert!(out.len() <= 16, "{out:?}");
        assert_eq!(show(&[&a, &b], 2).rows()[0], "msh❯ echo hi");
        // insert in the middle rewrites the tail only
        let c = layout(&pr("msh❯ "), "echo Xhi", 6, "", &[], 40);
        let s = show(&[&a, &b, &c], 2);
        assert_eq!(
            (s.rows()[0].as_str(), s.cursor()),
            ("msh❯ echo Xhi", (0, 11))
        );
    }

    #[test]
    fn render_shrink_clears_old_rows() {
        let long = "y".repeat(45);
        let a = layout(&pr("❯ "), &long, long.len(), "", &[], 20);
        assert_eq!(a.rows.len(), 3);
        let b = layout(&pr("❯ "), "y", 1, "", &[], 20);
        let s = show(&[&a, &b], 4);
        assert_eq!(s.rows()[..3], ["❯ y", "", ""]);
        assert_eq!(s.cursor(), (0, 3));
        // delete back to a shorter row on the same line
        let c = layout(&pr("❯ "), "", 0, "", &[], 20);
        assert_eq!(show(&[&a, &b, &c], 4).rows()[0], "❯");
    }

    #[test]
    fn render_rows_below_and_menu() {
        let mut m = super::super::menu::Menu::new((0..12).map(|i| format!("c{i}")).collect());
        m.next();
        let below = m.rows();
        let f = layout(&pr("❯ "), "x", 1, "", &below, 20);
        let s = show(&[&f], 14);
        assert_eq!(s.rows()[1], "c0");
        assert_eq!(s.rows()[10], "c9");
        assert_eq!(s.rows()[11], "2 more");
        assert_eq!(s.cursor(), (0, 3));
        // menu closed: the rows below are cleared
        let g = layout(&pr("❯ "), "x", 1, "", &[], 20);
        let s = show(&[&f, &g], 14);
        assert!(s.rows()[1..].iter().all(|r| r.is_empty()));
    }

    #[test]
    fn render_multi_line_prompt_and_escapes() {
        let p = PromptText {
            lines: vec!["\x1b[1;34m~/src\x1b[0m".into(), "\x1b[32m❯\x1b[0m ".into()],
            width_last: 2,
        };
        assert_eq!(visible_width(&p.lines[0]), 5);
        let f = layout(&p, "ls", 2, "", &[], 20);
        let s = show(&[&f], 3);
        assert_eq!(s.rows()[..2], ["~/src", "❯ ls"]);
        assert_eq!(s.cursor(), (1, 4));
    }

    #[test]
    fn render_rows_above_after_reflow() {
        let text = "z".repeat(30);
        let f = layout(&pr("msh❯ "), &text, 30, "", &[], 40);
        assert_eq!(rows_above(&f, 40), 0);
        assert_eq!(rows_above(&f, 20), 1); // cursor at col 35 → second row at width 20
        let g = layout(&pr("❯ "), "a\nb", 3, "", &[], 40);
        assert_eq!(rows_above(&g, 20), 1);
        // soft-wrapped rows join when the terminal gets wider
        let h = layout(&pr("❯ "), &text, 30, "", &[], 20);
        assert_eq!(h.cursor, (1, 12));
        assert_eq!(rows_above(&h, 40), 0);
        assert_eq!(rows_above(&h, 20), 1);
        assert_eq!(rows_above(&h, 10), 3);
    }
}
