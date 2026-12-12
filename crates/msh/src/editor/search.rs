//! Own Ctrl-R incremental search (pure).
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::collections::HashSet;

/// Incremental reverse search state.
pub struct Search {
    pub query: String,
    skip: usize,
    /// Buffer text and cursor before the search.
    pub saved: (String, usize),
}

/// Result of feeding a key to the search.
pub enum Step {
    Continue,
    Accept(String),
    Cancel,
    /// Accept, then the caller handles the key normally.
    AcceptThen(String),
}

impl Search {
    /// Start a search, remembering the buffer.
    pub fn new(text: String, cursor: usize) -> Search {
        Search {
            query: String::new(),
            skip: 0,
            saved: (text, cursor),
        }
    }

    fn nth<'a>(&self, lines: &'a [String], n: usize) -> Option<&'a str> {
        if self.query.is_empty() {
            return None;
        }
        let mut seen = HashSet::new();
        lines
            .iter()
            .rev()
            .map(String::as_str)
            .filter(|l| l.contains(&self.query) && seen.insert(*l))
            .nth(n)
    }

    /// Current match: newest first, distinct texts, the `skip`-th one.
    pub fn found<'a>(&self, lines: &'a [String]) -> Option<&'a str> {
        self.nth(lines, self.skip)
    }

    /// Handle a key.
    pub fn key(&mut self, k: KeyEvent, lines: &[String]) -> Step {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let plain = !ctrl && !k.modifiers.contains(KeyModifiers::ALT);
        let result = |s: &Search| {
            s.found(lines)
                .map_or_else(|| s.saved.0.clone(), str::to_string)
        };
        match k.code {
            KeyCode::Char('r') if ctrl => {
                if self.nth(lines, self.skip + 1).is_some() {
                    self.skip += 1;
                }
                Step::Continue
            }
            KeyCode::Char('g') if ctrl => Step::Cancel,
            KeyCode::Char(c) if plain => {
                self.query.push(c);
                self.skip = 0;
                Step::Continue
            }
            KeyCode::Backspace => {
                self.query.pop();
                self.skip = 0;
                Step::Continue
            }
            KeyCode::Enter => Step::Accept(result(self)),
            KeyCode::Esc => Step::Cancel,
            _ => Step::AcceptThen(result(self)),
        }
    }

    /// Status line: `bck-i-search: <query>_`, plus ` (no match)` when nothing is found.
    pub fn status(&self, lines: &[String]) -> String {
        let miss = !self.query.is_empty() && self.found(lines).is_none();
        format!(
            "bck-i-search: {}_{}",
            self.query,
            if miss { " (no match)" } else { "" }
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }
    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }
    fn lines() -> Vec<String> {
        ["git push", "ls", "git pull", "echo pu"]
            .map(String::from)
            .to_vec()
    }
    fn typed() -> Search {
        let l = lines();
        let mut s = Search::new("old".into(), 3);
        s.key(ctrl('r'), &l);
        s.key(k(KeyCode::Char('p')), &l);
        s.key(k(KeyCode::Char('u')), &l);
        s
    }

    #[test]
    fn cycles_older_and_stops() {
        let l = lines();
        let mut s = typed();
        assert_eq!(s.found(&l), Some("echo pu"));
        for want in ["git pull", "git push", "git push"] {
            s.key(ctrl('r'), &l);
            assert_eq!(s.found(&l), Some(want));
        }
        assert!(matches!(s.key(k(KeyCode::Enter), &l), Step::Accept(t) if t == "git push"));
    }

    #[test]
    fn esc_cancels_and_backspace_resets() {
        let l = lines();
        let mut s = typed();
        s.key(ctrl('r'), &l);
        s.key(k(KeyCode::Backspace), &l);
        assert_eq!(s.query, "p");
        assert_eq!(s.found(&l), Some("echo pu"));
        assert!(matches!(s.key(k(KeyCode::Esc), &l), Step::Cancel));
        assert!(matches!(typed().key(ctrl('g'), &l), Step::Cancel));
    }

    #[test]
    fn other_key_accepts_then() {
        let l = lines();
        let mut s = typed();
        assert!(matches!(s.key(k(KeyCode::Left), &l), Step::AcceptThen(t) if t == "echo pu"));
        let mut e = Search::new("old".into(), 3);
        assert!(matches!(e.key(k(KeyCode::Left), &l), Step::AcceptThen(t) if t == "old"));
    }

    #[test]
    fn status_text() {
        let l = lines();
        let mut s = typed();
        assert_eq!(s.status(&l), "bck-i-search: pu_");
        s.key(k(KeyCode::Char('z')), &l);
        assert_eq!(s.status(&l), "bck-i-search: puz_ (no match)");
    }
}
