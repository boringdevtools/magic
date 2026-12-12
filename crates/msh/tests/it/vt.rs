//! Tiny VT screen model for tests: CR LF BS, CUU/CUD/CUF/CUB, CHA, CUP, EL, ED, SGR ignored,
//! wide chars by unicode-width, deferred autowrap at the right margin. No scrolling history.
#![allow(dead_code)]
use unicode_width::UnicodeWidthChar;

pub struct Screen {
    rows: usize,
    cols: usize,
    grid: Vec<Vec<char>>, // '\0' = right half of a wide char
    row: usize,
    col: usize,
    wrap: bool,
    esc: Option<String>,
}

impl Screen {
    pub fn new(rows: usize, cols: usize) -> Self {
        Screen {
            rows,
            cols,
            grid: vec![vec![' '; cols]; rows],
            row: 0,
            col: 0,
            wrap: false,
            esc: None,
        }
    }

    pub fn cursor(&self) -> (usize, usize) {
        (self.row, self.col)
    }

    /// Rows as text, trailing spaces trimmed.
    pub fn rows(&self) -> Vec<String> {
        self.grid
            .iter()
            .map(|r| {
                r.iter()
                    .filter(|c| **c != '\0')
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect()
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        for ch in String::from_utf8_lossy(bytes).chars() {
            self.put(ch);
        }
    }

    fn linefeed(&mut self) {
        if self.row + 1 == self.rows {
            self.grid.remove(0);
            self.grid.push(vec![' '; self.cols]);
        } else {
            self.row += 1;
        }
    }

    fn put(&mut self, ch: char) {
        if let Some(mut s) = self.esc.take() {
            s.push(ch);
            if s == "\x1b" {
                if ch == '\x1b' {
                    self.esc = Some(s);
                }
            } else if s.len() == 2 {
                // ESC x: only CSI introduces a sequence we model
                if ch == '[' {
                    self.esc = Some(s);
                }
            } else if ch.is_ascii_alphabetic() || ch == '@' || ch == '~' {
                self.csi(&s[2..s.len() - 1], ch);
            } else {
                self.esc = Some(s);
            }
            return;
        }
        match ch {
            '\x1b' => self.esc = Some("\x1b".into()),
            '\r' => {
                self.col = 0;
                self.wrap = false;
            }
            '\n' => {
                self.linefeed();
                self.wrap = false;
            }
            '\x08' => {
                self.col = self.col.saturating_sub(1);
                self.wrap = false;
            }
            c if c.is_control() => {}
            c => {
                let w = c.width().unwrap_or(0);
                if w == 0 {
                    return;
                }
                if self.wrap || self.col + w > self.cols {
                    self.col = 0;
                    self.linefeed();
                    self.wrap = false;
                }
                self.grid[self.row][self.col] = c;
                if w == 2 {
                    self.grid[self.row][self.col + 1] = '\0';
                }
                self.col += w;
                if self.col >= self.cols {
                    self.col = self.cols - 1;
                    self.wrap = true;
                }
            }
        }
    }

    fn csi(&mut self, params: &str, fin: char) {
        let n: Vec<usize> = params
            .split(';')
            .map(|p| p.trim_start_matches('?').parse().unwrap_or(0))
            .collect();
        let p0 = n[0].max(1);
        self.wrap = false;
        match fin {
            'A' => self.row = self.row.saturating_sub(p0),
            'B' => self.row = (self.row + p0).min(self.rows - 1),
            'C' => self.col = (self.col + p0).min(self.cols - 1),
            'D' => self.col = self.col.saturating_sub(p0),
            'G' => self.col = (p0 - 1).min(self.cols - 1),
            'H' | 'f' => {
                self.row = (p0 - 1).min(self.rows - 1);
                self.col = (n.get(1).copied().unwrap_or(1).max(1) - 1).min(self.cols - 1);
            }
            'K' => {
                let (from, to) = match n[0] {
                    1 => (0, self.col + 1),
                    2 => (0, self.cols),
                    _ => (self.col, self.cols),
                };
                self.grid[self.row][from..to].fill(' ');
            }
            'J' => match n[0] {
                2 | 3 => self.grid.iter_mut().for_each(|r| r.fill(' ')),
                1 => {
                    self.grid[..self.row].iter_mut().for_each(|r| r.fill(' '));
                    self.grid[self.row][..=self.col].fill(' ');
                }
                _ => {
                    self.grid[self.row][self.col..].fill(' ');
                    self.grid[self.row + 1..]
                        .iter_mut()
                        .for_each(|r| r.fill(' '));
                }
            },
            _ => {} // SGR (m) and anything else: ignored
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(rows: usize, cols: usize, input: &str) -> Screen {
        let mut s = Screen::new(rows, cols);
        s.feed(input.as_bytes());
        s
    }

    #[test]
    fn autowrap_at_col_80() {
        let input = "a".repeat(80) + "b";
        let s = screen(3, 80, &input);
        assert_eq!(s.rows(), vec!["a".repeat(80), "b".into(), "".into()]);
        // exactly 80 chars: still on row 0 (deferred wrap)
        let s = screen(3, 80, &"a".repeat(80));
        assert_eq!(s.cursor().0, 0);
        assert_eq!(s.rows()[1], "");
    }

    #[test]
    fn erase_line_and_cup() {
        let s = screen(3, 10, "hello\x1b[2K\rx\x1b[2;3Hyz\x1b[1;4Hq");
        assert_eq!(s.rows(), vec!["x  q".to_string(), "  yz".into(), "".into()]);
        let s = screen(2, 10, "abcdef\x1b[3D\x1b[K");
        assert_eq!(s.rows()[0], "abc");
    }

    #[test]
    fn sgr_ignored_and_cursor_moves() {
        let s = screen(
            3,
            10,
            "\x1b[1;31mred\x1b[0m\x1b[2D\x1b[1Cx\x1b[B\x1b[Gz\x1b[A!",
        );
        assert_eq!(s.rows()[0], "r!x");
        assert_eq!(s.rows()[1], "z");
        let _ = s;
    }

    #[test]
    fn wide_char_at_last_column_wraps() {
        let input = "a".repeat(79) + "世";
        let s = screen(3, 80, &input);
        assert_eq!(s.rows()[0], "a".repeat(79));
        assert_eq!(s.rows()[1], "世");
        assert_eq!(s.cursor(), (1, 2));
    }

    #[test]
    fn scrolls_at_bottom() {
        let s = screen(2, 5, "a\r\nb\r\nc");
        assert_eq!(s.rows(), vec!["b".to_string(), "c".into()]);
    }
}
