//! Per-line start states of a buffer, relexed lazily from the first edit.

use super::lang::{Lang, Span, State};
use super::line;

/// Start state of every line, kept in sync with a buffer.
///
/// Usage: after changing the buffer tell the cache ([`edit`](Cache::edit) for a
/// changed line, [`splice`](Cache::splice) for inserted/removed lines), then call
/// [`sync`](Cache::sync) before asking for [`spans`](Cache::spans). Call `sync`
/// between structural edits (do not batch several `splice`s). `sync` relexes from the
/// first dirty line and stops as soon as a line's end state equals the state
/// cached for the next line (the lexer re-converged), so most edits cost one line.
#[derive(Debug, Clone)]
pub struct Cache {
    lang: Lang,
    /// `starts[i]` = state at the start of line `i`; length = lines + 1.
    starts: Vec<State>,
    /// (first dirty line, lines `< min_end` must be relexed before stopping).
    dirty: Option<(usize, usize)>,
}

impl Cache {
    /// Empty cache; the first `sync` lexes the whole buffer.
    pub fn new(lang: Lang) -> Cache {
        Cache {
            lang,
            starts: vec![State::default()],
            dirty: Some((0, usize::MAX)),
        }
    }

    pub fn lang(&self) -> Lang {
        self.lang
    }

    fn mark(&mut self, from: usize, min_end: usize) {
        self.dirty = Some(match self.dirty {
            Some((f, e)) => (f.min(from), e.max(min_end)),
            None => (from, min_end),
        });
    }

    /// Line `line` changed text (same line count).
    pub fn edit(&mut self, line: usize) {
        self.mark(line, line + 1);
    }

    /// `removed` lines at `at` were replaced by `inserted` new lines.
    pub fn splice(&mut self, at: usize, removed: usize, inserted: usize) {
        let at = at.min(self.starts.len() - 1);
        let old = std::mem::take(&mut self.starts);
        let mut new = Vec::with_capacity(old.len() + inserted);
        if inserted == 0 {
            new.extend_from_slice(&old[..=at]);
            if let Some(rest) = old.get(at + removed + 1..) {
                new.extend_from_slice(rest);
            }
        } else {
            new.extend_from_slice(&old[..=at]);
            new.extend(std::iter::repeat_n(State::default(), inserted - 1));
            if let Some(rest) = old.get(at + removed..) {
                new.extend_from_slice(rest);
            }
        }
        if new.is_empty() {
            new.push(State::default());
        }
        self.starts = new;
        self.mark(at, at + inserted + 1);
    }

    /// Relex dirty lines of a buffer with `n_lines` lines (`get(i)` = text of line
    /// `i`, no newline). Returns how many lines were relexed.
    pub fn sync<'a>(&mut self, n_lines: usize, get: impl Fn(usize) -> &'a str) -> usize {
        let Some((from, min_end)) = self.dirty.take() else {
            if self.starts.len() == n_lines + 1 {
                return 0;
            }
            self.starts.resize(n_lines + 1, State::default());
            return self.relex(n_lines.saturating_sub(1), usize::MAX, n_lines, get);
        };
        if self.starts.len() != n_lines + 1 {
            self.starts.resize(n_lines + 1, State::default());
        }
        self.relex(from, min_end, n_lines, get)
    }

    fn relex<'a>(
        &mut self,
        from: usize,
        min_end: usize,
        n: usize,
        get: impl Fn(usize) -> &'a str,
    ) -> usize {
        let mut count = 0;
        let mut st = self.starts[from.min(n)];
        for j in from..n {
            line(self.lang, &mut st, get(j));
            count += 1;
            if j + 1 >= min_end && self.starts[j + 1] == st {
                break;
            }
            self.starts[j + 1] = st;
        }
        count
    }

    /// Start state of line `idx` (default when unknown).
    pub fn start(&self, idx: usize) -> State {
        self.starts.get(idx).copied().unwrap_or_default()
    }

    /// Spans of line `idx` with text `text` (requires a prior `sync`).
    pub fn spans(&self, idx: usize, text: &str) -> Vec<Span> {
        let mut st = self.start(idx);
        line(self.lang, &mut st, text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hl::Tok;

    fn buf(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn sync(c: &mut Cache, b: &[String]) -> usize {
        c.sync(b.len(), |i| b[i].as_str())
    }

    #[test]
    fn first_sync_lexes_all() {
        let b = buf(&["a", "/* c", "b", "*/ x", "d"]);
        let mut c = Cache::new(Lang::Js);
        assert_eq!(sync(&mut c, &b), 5);
        assert_eq!(sync(&mut c, &b), 0);
        assert_eq!(c.spans(2, "b")[0].tok, Tok::Comment);
        assert_eq!(c.start(4), State::default());
    }

    #[test]
    fn edit_reconverges_and_stops_early() {
        let mut b = buf(&["a", "/* c", "b", "*/ x", "d", "e", "f"]);
        let mut c = Cache::new(Lang::Js);
        sync(&mut c, &b);
        assert_ne!(c.start(2), State::default());
        // remove the opener: lines 1..3 change, 4.. converge
        b[1] = "c".into();
        c.edit(1);
        assert_eq!(sync(&mut c, &b), 3);
        assert_eq!(c.start(2), State::default());
        assert_eq!(c.spans(2, "b"), vec![]);
        // put it back: same distance
        b[1] = "/* c".into();
        c.edit(1);
        assert_eq!(sync(&mut c, &b), 3);
        assert_ne!(c.start(2), State::default());
        // a harmless edit relexes exactly one line
        b[5] = "ee".into();
        c.edit(5);
        assert_eq!(sync(&mut c, &b), 1);
        // an unterminated opener changes everything after it
        b[4] = "/*".into();
        c.edit(4);
        assert_eq!(sync(&mut c, &b), 3);
        assert_ne!(c.start(6), State::default());
    }

    #[test]
    fn splice_insert_and_remove() {
        let mut b = buf(&["a", "b", "c", "d"]);
        let mut c = Cache::new(Lang::Js);
        sync(&mut c, &b);
        b.insert(1, "/*".into());
        c.splice(1, 0, 1);
        assert_eq!(sync(&mut c, &b), 4);
        assert_ne!(c.start(4), State::default());
        b.remove(1);
        c.splice(1, 1, 0);
        sync(&mut c, &b);
        assert_eq!(c.start(4), State::default());
        for i in 0..b.len() {
            assert_eq!(c.start(i), State::default());
        }
        // multi-line replace stays consistent with a fresh cache
        b.splice(1..2, ["/*".to_string(), "x".to_string(), "*/".to_string()]);
        c.splice(1, 1, 3);
        sync(&mut c, &b);
        let mut fresh = Cache::new(Lang::Js);
        sync(&mut fresh, &b);
        for i in 0..=b.len() {
            assert_eq!(c.start(i), fresh.start(i), "line {i}");
        }
    }

    #[test]
    fn rust_nesting_depth_in_state() {
        let b = buf(&["/* a /* b", "*/", "x */ fn"]);
        let mut c = Cache::new(Lang::Rust);
        sync(&mut c, &b);
        assert_ne!(c.start(1), c.start(2));
        assert_eq!(c.start(3), State::default());
    }
}
