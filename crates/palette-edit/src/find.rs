//! Find: case-insensitive substring unless the query has an uppercase letter; matches of the
//! visible rows, count, next/prev; accept selects the current match. Owner: E1.4.

use crate::buffer::Buffer;
use crate::pos::Pos;

/// Matches kept at most (a query like `e` on 500 kB).
pub const MAX_MATCHES: usize = 50_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FindCmd {
    /// Ctrl+F: open the bar (prefilled with the selection, if one line).
    Open,
    /// The query changed.
    Query(String),
    Next,
    Prev,
    /// Esc/Enter in the bar: close it, select the current match.
    Accept,
    /// Close without moving the caret.
    Close,
}

/// What the host shows in the find bar.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FindBar {
    pub query: String,
    /// Matches in the whole text.
    pub count: usize,
    /// 0-based index of the current match.
    pub current: Option<usize>,
}

fn fold(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// All non-overlapping matches, per line, in document order. Case-insensitive unless the query
/// has an uppercase letter. An empty query or one with `\n` matches nothing.
pub fn find_all(buf: &Buffer, query: &str) -> Vec<(Pos, Pos)> {
    let mut out = Vec::new();
    if query.is_empty() || query.contains('\n') {
        return out;
    }
    let exact = query.chars().any(char::is_uppercase);
    let q: Vec<char> = query
        .chars()
        .map(|c| if exact { c } else { fold(c) })
        .collect();
    for (li, line) in buf.lines().iter().enumerate() {
        let cs: Vec<(usize, char)> = line.char_indices().collect();
        let mut i = 0;
        while i + q.len() <= cs.len() {
            let hit = q.iter().enumerate().all(|(k, &qc)| {
                (if exact {
                    cs[i + k].1
                } else {
                    fold(cs[i + k].1)
                }) == qc
            });
            let end = cs.get(i + q.len()).map_or(line.len(), |&(b, _)| b);
            if hit
                && crate::pos::snap(line, cs[i].0) == cs[i].0
                && crate::pos::snap(line, end) == end
            {
                out.push((Pos::new(li, cs[i].0), Pos::new(li, end)));
                if out.len() >= MAX_MATCHES {
                    return out;
                }
                i += q.len();
            } else {
                i += 1;
            }
        }
    }
    out
}

/// Open bar state kept by the editor; matches cached per buffer revision.
#[derive(Debug, Clone, Default)]
pub struct FindState {
    pub query: String,
    pub current: Option<usize>,
    rev: Option<u64>,
    matches: Vec<(Pos, Pos)>,
}

impl FindState {
    pub fn new(query: String) -> FindState {
        FindState {
            query,
            ..FindState::default()
        }
    }

    pub fn matches(&mut self, buf: &Buffer) -> &[(Pos, Pos)] {
        if self.rev != Some(buf.rev()) {
            self.matches = find_all(buf, &self.query);
            self.rev = Some(buf.rev());
            if self.current.is_some_and(|c| c >= self.matches.len()) {
                self.current = if self.matches.is_empty() {
                    None
                } else {
                    Some(0)
                };
            }
        }
        &self.matches
    }

    /// Forget the cache (query changed).
    pub fn invalidate(&mut self) {
        self.rev = None;
    }

    /// Index of the first match starting at or after `p` (wraps; `None` without matches).
    pub fn first_from(&mut self, buf: &Buffer, p: Pos) -> Option<usize> {
        let m = self.matches(buf);
        if m.is_empty() {
            return None;
        }
        let i = m.partition_point(|&(s, _)| s < p);
        Some(if i >= m.len() { 0 } else { i })
    }

    /// Step the current match (wrapping).
    pub fn step(&mut self, buf: &Buffer, forward: bool) -> Option<usize> {
        let n = self.matches(buf).len();
        if n == 0 {
            self.current = None;
            return None;
        }
        self.current = Some(match (self.current, forward) {
            (None, true) => 0,
            (None, false) => n - 1,
            (Some(c), true) => (c + 1) % n,
            (Some(c), false) => (c + n - 1) % n,
        });
        self.current
    }

    pub fn bar(&mut self, buf: &Buffer) -> FindBar {
        let count = self.matches(buf).len();
        FindBar {
            query: self.query.clone(),
            count,
            current: self.current,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spans(text: &str, q: &str) -> Vec<(usize, usize, usize)> {
        find_all(&Buffer::from_text(text), q)
            .into_iter()
            .map(|(a, b)| (a.line, a.col, b.col))
            .collect()
    }

    #[test]
    fn find_table() {
        type Case<'a> = (&'a str, &'a str, &'a [(usize, usize, usize)]);
        let cases: &[Case] = &[
            ("Foo foo FOO", "foo", &[(0, 0, 3), (0, 4, 7), (0, 8, 11)]),
            ("Foo foo FOO", "Foo", &[(0, 0, 3)]),
            ("aaaa", "aa", &[(0, 0, 2), (0, 2, 4)]),
            ("a\nxa", "a", &[(0, 0, 1), (1, 1, 2)]),
            ("a", "", &[]),
            ("a\nb", "a\nb", &[]),
            ("x\u{4e2d}y", "\u{4e2d}", &[(0, 1, 4)]),
            ("ÄÖ äö", "ä", &[(0, 0, 2), (0, 5, 7)]),
            ("e\u{301} e", "e", &[(0, 4, 5)]),
        ];
        for (t, q, want) in cases {
            assert_eq!(spans(t, q), *want, "{t:?} {q:?}");
        }
    }

    #[test]
    fn find_state_step_and_cache() {
        let b = Buffer::from_text("ab ab\nab");
        let mut f = FindState::new("ab".into());
        assert_eq!(f.first_from(&b, Pos::new(0, 1)), Some(1));
        assert_eq!(f.first_from(&b, Pos::new(1, 1)), Some(0), "wraps");
        assert_eq!(f.step(&b, false), Some(2));
        assert_eq!(f.step(&b, true), Some(0));
        let bar = f.bar(&b);
        assert_eq!((bar.count, bar.current), (3, Some(0)));
        f.query = "zz".into();
        f.invalidate();
        assert_eq!(f.step(&b, true), None);
    }
}
