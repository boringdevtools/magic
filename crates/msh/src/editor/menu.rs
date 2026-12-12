//! Completion list state: rows ≤ 10, select, scroll, common prefix. `Completion` is what the editor
//! applies; filled from `complete::Candidates` (the `From` impl below).
use super::render::Style;
use crate::complete::Candidates;

pub const ROWS: usize = 10;

/// Replace `text[start..end]` with `insert`; `list` non-empty opens the menu, choosing item i puts
/// `list[i]` where `insert` went.
#[derive(Debug, Default, PartialEq)]
pub struct Completion {
    pub start: usize,
    pub end: usize,
    pub insert: String,
    pub list: Vec<String>,
}

impl From<Candidates> for Completion {
    fn from(c: Candidates) -> Completion {
        let Some(m) = c.merge() else {
            return Completion::default();
        };
        Completion {
            start: c.start,
            end: c.end,
            insert: m.insert,
            list: m.menu.into_iter().map(|x| x.text).collect(),
        }
    }
}

#[derive(Debug)]
pub struct Menu {
    pub items: Vec<String>,
    pub sel: Option<usize>,
    top: usize,
}

impl Menu {
    pub fn new(items: Vec<String>) -> Menu {
        Menu {
            items,
            sel: None,
            top: 0,
        }
    }

    fn scroll(&mut self) {
        let s = self.sel.unwrap_or(0);
        if s < self.top {
            self.top = s;
        } else if s >= self.top + ROWS {
            self.top = s + 1 - ROWS;
        }
    }

    pub fn next(&mut self) {
        let n = self.items.len().max(1);
        self.sel = Some(self.sel.map_or(0, |s| (s + 1) % n));
        self.scroll();
    }

    pub fn prev(&mut self) {
        let n = self.items.len().max(1);
        self.sel = Some(self.sel.map_or(n - 1, |s| (s + n - 1) % n));
        self.scroll();
    }

    pub fn selected(&self) -> Option<&str> {
        self.sel.and_then(|s| self.items.get(s)).map(String::as_str)
    }

    /// Visible rows (selected one reversed) and `N more` when the list is longer than `ROWS`.
    pub fn rows(&self) -> Vec<(String, Style)> {
        let mut v: Vec<_> = (self.top..self.items.len().min(self.top + ROWS))
            .map(|i| {
                let st = if Some(i) == self.sel {
                    Style::Rev
                } else {
                    Style::Plain
                };
                (self.items[i].clone(), st)
            })
            .collect();
        let more = self.items.len().saturating_sub(v.len());
        if more > 0 {
            v.push((format!("{more} more"), Style::Dim));
        }
        v
    }
}

/// Longest common prefix (on char boundaries).
pub fn common_prefix(items: &[String]) -> &str {
    let Some(first) = items.first() else {
        return "";
    };
    let mut end = first.len();
    for it in &items[1..] {
        end = first[..end]
            .char_indices()
            .zip(it.chars())
            .find(|((_, a), b)| a != b)
            .map_or(end.min(it.len()), |((i, _), _)| i);
    }
    &first[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_rows_select_scroll() {
        let mut m = Menu::new((0..12).map(|i| format!("c{i}")).collect());
        let r = m.rows();
        assert_eq!(r.len(), 11);
        assert_eq!(r[10], ("2 more".into(), Style::Dim));
        m.next();
        assert_eq!(m.selected(), Some("c0"));
        assert_eq!(m.rows()[0].1, Style::Rev);
        for _ in 0..10 {
            m.next();
        }
        assert_eq!(m.selected(), Some("c10"));
        assert_eq!(m.rows()[0].0, "c1");
        assert_eq!(m.rows()[9], ("c10".into(), Style::Rev));
        m.next();
        m.next();
        assert_eq!(m.selected(), Some("c0"));
        assert_eq!(m.rows()[0].0, "c0");
        m.prev();
        assert_eq!(m.selected(), Some("c11"));
        let mut m = Menu::new(vec!["a".into(), "b".into()]);
        m.prev();
        assert_eq!(m.selected(), Some("b"));
        assert_eq!(m.rows().len(), 2);
    }

    #[test]
    fn menu_common_prefix() {
        let v = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(common_prefix(&v(&["src/main.rs", "src/my dir/"])), "src/m");
        assert_eq!(common_prefix(&v(&["héa", "héb"])), "hé");
        assert_eq!(common_prefix(&v(&["abc", "ab"])), "ab");
        assert_eq!(common_prefix(&v(&["x"])), "x");
        assert_eq!(common_prefix(&[]), "");
    }
}
