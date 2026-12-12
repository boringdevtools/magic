//! Text + cursor (byte index on a char boundary), key -> `Action`, one kill slot (T6).
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[derive(Debug, Default)]
pub struct Buffer {
    pub text: String,
    pub cursor: usize,
    pub kill: String,
}

/// What a key asks of the editor loop beyond editing the buffer.
#[derive(Debug, PartialEq)]
pub enum Action {
    Edit,
    Submit,
    Eof,
    Interrupted,
    Clear,
    Complete,
    HistPrev,
    HistNext,
    Search,
    None,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// End of the first word of `s` (leading non-word chars included).
fn word_end(s: &str) -> usize {
    let skip = s.len() - s.trim_start_matches(|c| !is_word(c)).len();
    skip + s[skip..].find(|c| !is_word(c)).unwrap_or(s.len() - skip)
}

impl Buffer {
    pub fn new(text: &str) -> Buffer {
        Buffer {
            text: text.into(),
            cursor: text.len(),
            kill: String::new(),
        }
    }

    pub fn insert(&mut self, s: &str) {
        self.text.insert_str(self.cursor, s);
        self.cursor += s.len();
    }

    fn prev(&self) -> usize {
        self.text[..self.cursor]
            .char_indices()
            .next_back()
            .map_or(0, |(i, _)| i)
    }

    fn next(&self) -> usize {
        self.text[self.cursor..]
            .chars()
            .next()
            .map_or(self.cursor, |c| self.cursor + c.len_utf8())
    }

    fn line_start(&self) -> usize {
        self.text[..self.cursor].rfind('\n').map_or(0, |i| i + 1)
    }

    fn line_end(&self) -> usize {
        self.text[self.cursor..]
            .find('\n')
            .map_or(self.text.len(), |i| self.cursor + i)
    }

    /// Start of the word before the cursor; `word` = alnum run, else a non-space run (Ctrl-W).
    fn word_left(&self, alnum: bool) -> usize {
        let sep = |c: char| {
            if alnum {
                !is_word(c)
            } else {
                c.is_whitespace()
            }
        };
        let head = &self.text[..self.cursor];
        let end = head.trim_end_matches(sep).len();
        head[..end].rfind(sep).map_or(0, |i| {
            i + head[i..].chars().next().map_or(1, char::len_utf8)
        })
    }

    fn word_right(&self) -> usize {
        self.cursor + word_end(&self.text[self.cursor..])
    }

    /// Cut `a..b` into the kill slot.
    fn cut(&mut self, a: usize, b: usize) {
        if a < b {
            self.kill = self.text[a..b].to_string();
            self.text.replace_range(a..b, "");
            self.cursor = a;
        }
    }

    /// Apply one key. `hint` = the suggestion shown after the buffer (accepted by Right/End/Ctrl-E at
    /// the end, one word by Alt-F).
    pub fn key(&mut self, k: KeyEvent, hint: &str) -> Action {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        let at_end = self.cursor == self.text.len();
        match k.code {
            KeyCode::Char(c) if ctrl => match c {
                'a' => self.cursor = self.line_start(),
                'e' if at_end && !hint.is_empty() => self.insert(hint),
                'e' => self.cursor = self.line_end(),
                'b' => self.cursor = self.prev(),
                'f' if at_end && !hint.is_empty() => self.insert(hint),
                'f' => self.cursor = self.next(),
                'd' if self.text.is_empty() => return Action::Eof,
                'd' => {
                    let n = self.next();
                    self.text.replace_range(self.cursor..n, "");
                }
                'c' => return Action::Interrupted,
                'h' => return self.key(KeyEvent::from(KeyCode::Backspace), hint),
                'w' => self.cut(self.word_left(false), self.cursor),
                'u' => self.cut(self.line_start(), self.cursor),
                'k' => self.cut(self.cursor, self.line_end()),
                'y' => {
                    let k = self.kill.clone();
                    self.insert(&k);
                }
                'l' => return Action::Clear,
                'r' => return Action::Search,
                'p' => return Action::HistPrev,
                'n' => return Action::HistNext,
                'j' | 'm' => return self.enter(),
                _ => return Action::None,
            },
            KeyCode::Char(c) if alt => match c {
                'b' => self.cursor = self.word_left(true),
                'f' if at_end && !hint.is_empty() => {
                    self.insert(&hint[..word_end(hint)]);
                }
                'f' => self.cursor = self.word_right(),
                'd' => self.cut(self.cursor, self.word_right()),
                _ => return Action::None,
            },
            KeyCode::Char(c) => self.insert(c.encode_utf8(&mut [0; 4])),
            KeyCode::Backspace if alt => self.cut(self.word_left(true), self.cursor),
            KeyCode::Backspace => {
                let p = self.prev();
                self.text.replace_range(p..self.cursor, "");
                self.cursor = p;
            }
            KeyCode::Delete => {
                let n = self.next();
                self.text.replace_range(self.cursor..n, "");
            }
            KeyCode::Left => self.cursor = self.prev(),
            KeyCode::Right | KeyCode::End if at_end && !hint.is_empty() => self.insert(hint),
            KeyCode::Right => self.cursor = self.next(),
            KeyCode::Home => self.cursor = self.line_start(),
            KeyCode::End => self.cursor = self.line_end(),
            KeyCode::Up => return Action::HistPrev,
            KeyCode::Down => return Action::HistNext,
            KeyCode::Tab => return Action::Complete,
            KeyCode::Enter => return self.enter(),
            _ => return Action::None,
        }
        Action::Edit
    }

    /// D7: Enter on an incomplete buffer inserts a newline.
    fn enter(&mut self) -> Action {
        if crate::parse::incomplete(&self.text) {
            self.insert("\n");
            Action::Edit
        } else {
            Action::Submit
        }
    }

    /// Insert pasted text; CR LF and CR become LF.
    pub fn paste(&mut self, s: &str) {
        self.insert(&s.replace("\r\n", "\n").replace('\r', "\n"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(c: KeyCode) -> KeyEvent {
        KeyEvent::from(c)
    }
    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }
    fn alt(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::ALT)
    }
    fn typed(s: &str) -> Buffer {
        let mut b = Buffer::default();
        for c in s.chars() {
            b.key(k(KeyCode::Char(c)), "");
        }
        b
    }

    #[test]
    fn buffer_insert_and_move() {
        let mut b = typed("héllo");
        b.key(k(KeyCode::Left), "");
        b.key(k(KeyCode::Left), "");
        b.key(k(KeyCode::Char('X')), "");
        assert_eq!(b.text, "hélXlo");
        b.key(ctrl('a'), "");
        assert_eq!(b.cursor, 0);
        b.key(ctrl('e'), "");
        assert_eq!(b.cursor, b.text.len());
        b.key(k(KeyCode::Backspace), "");
        b.key(k(KeyCode::Home), "");
        b.key(k(KeyCode::Right), "");
        b.key(k(KeyCode::Right), "");
        assert_eq!(&b.text[b.cursor..], "lXl");
        b.key(k(KeyCode::Delete), "");
        assert_eq!(b.text, "héXl");
    }

    #[test]
    fn buffer_words() {
        let mut b = typed("git push origin");
        b.key(alt('b'), "");
        assert_eq!(b.cursor, 9);
        b.key(alt('b'), "");
        assert_eq!(b.cursor, 4);
        b.key(alt('f'), "");
        assert_eq!(b.cursor, 8);
        b.key(alt('f'), "");
        assert_eq!(b.cursor, 15);
        let mut b = typed("a b/c ");
        b.key(ctrl('w'), "");
        assert_eq!(b.text, "a ");
        assert_eq!(b.kill, "b/c ");
        let mut b = typed("git push");
        b.key(k(KeyCode::Backspace), "");
        b.key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::ALT), "");
        assert_eq!(b.text, "git ");
    }

    #[test]
    fn buffer_kill_yank() {
        let mut b = typed("echo hi");
        b.key(ctrl('u'), "");
        assert_eq!(b.text, "");
        b.key(ctrl('y'), "");
        assert_eq!(b.text, "echo hi");
        b.key(ctrl('a'), "");
        b.key(alt('f'), "");
        b.key(ctrl('k'), "");
        assert_eq!(b.text, "echo");
        b.key(ctrl('y'), "");
        assert_eq!(b.text, "echo hi");
    }

    #[test]
    fn buffer_ctrl_d_c_enter() {
        let mut b = Buffer::default();
        assert_eq!(b.key(ctrl('d'), ""), Action::Eof);
        let mut b = typed("ab");
        b.key(ctrl('a'), "");
        assert_eq!(b.key(ctrl('d'), ""), Action::Edit);
        assert_eq!(b.text, "b");
        assert_eq!(b.key(ctrl('c'), ""), Action::Interrupted);
        let mut b = typed("echo \"x");
        assert_eq!(b.key(k(KeyCode::Enter), ""), Action::Edit);
        assert_eq!(b.text, "echo \"x\n");
        b.key(k(KeyCode::Char('"')), "");
        assert_eq!(b.key(k(KeyCode::Enter), ""), Action::Submit);
    }

    #[test]
    fn buffer_hint_accept_and_lines() {
        let mut b = typed("git p");
        b.key(alt('f'), "ush origin");
        assert_eq!(b.text, "git push");
        b.key(k(KeyCode::Right), " origin");
        assert_eq!(b.text, "git push origin");
        let mut b = typed("a");
        b.key(k(KeyCode::Left), "");
        b.key(k(KeyCode::Right), "bc");
        assert_eq!(b.text, "a", "Right inside the text only moves");
        let mut b = Buffer::default();
        b.paste("echo a\r\necho b");
        assert_eq!(b.text, "echo a\necho b");
        b.key(ctrl('a'), "");
        assert_eq!(b.cursor, 7);
        b.key(ctrl('k'), "");
        assert_eq!(b.text, "echo a\n");
    }
}
