//! The window of a search: its answer, its sources and what else was found. Pure: keys in, wishes
//! out.

use super::engines::url_encode;
use super::note::{self, Note, Report};
use super::results::{Results, key as same_page};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// What Claude is told when the pages have changed.
pub const AGAIN: &str = "There are new pages, or the user kept or removed some: read the list again and bring the answer up to date.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    /// Index in the sources of the note.
    Source(usize),
    /// Index in what was found.
    Found(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wish {
    Nothing,
    Open(String),
    /// The changed text of the note.
    Write(String),
    Drop(String),
    Search(String),
    /// Something for Claude.
    Ask(String),
    Quit,
}

#[derive(Default)]
pub struct App {
    pub text: String,
    pub note: Note,
    pub results: Results,
    pub report: Report,
    pub sel: usize,
    pub scroll: u16,
    /// What is typed after `/`.
    pub input: Option<String>,
    pub msg: String,
}

impl App {
    pub fn take(&mut self, text: String, results: Results, report: Report) {
        let on = self.rows().get(self.sel).and_then(|r| self.url(r));
        self.note = note::parse(&text);
        (self.text, self.results, self.report) = (text, results, report);
        // The selection stays on its page while the list changes above it.
        let rows = self.rows();
        let at = on.and_then(|u| {
            let same = |r: &Row| self.url(r).is_some_and(|v| same_page(&v) == same_page(&u));
            rows.iter().position(same)
        });
        self.sel = at.unwrap_or(self.sel).min(rows.len().saturating_sub(1));
    }

    pub fn rows(&self) -> Vec<Row> {
        let mut all: Vec<Row> = (0..self.note.sources.len()).map(Row::Source).collect();
        let listed: Vec<String> = self
            .note
            .sources
            .iter()
            .map(|s| same_page(&s.url))
            .collect();
        all.extend(
            self.results
                .found
                .iter()
                .enumerate()
                .filter(|(_, f)| !f.dropped && !listed.contains(&same_page(&f.url)))
                .map(|(i, _)| Row::Found(i)),
        );
        all
    }

    pub fn url(&self, r: &Row) -> Option<String> {
        match r {
            Row::Source(i) => self.note.sources.get(*i).map(|s| s.url.clone()),
            Row::Found(i) => self.results.found.get(*i).map(|f| f.url.clone()),
        }
    }

    fn selected(&self) -> Option<Row> {
        self.rows().get(self.sel).cloned()
    }

    /// Selects the page with this address.
    pub fn select(&mut self, url: &str) -> bool {
        let rows = self.rows();
        let same = |r: &Row| self.url(r).is_some_and(|u| same_page(&u) == same_page(url));
        let at = rows.iter().position(same);
        self.sel = at.unwrap_or(self.sel);
        at.is_some()
    }

    pub fn key(&mut self, k: KeyEvent) -> Wish {
        self.msg.clear();
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && k.code == KeyCode::Char('c') {
            return Wish::Quit;
        }
        if let Some(t) = &mut self.input {
            match k.code {
                KeyCode::Esc => self.input = None,
                KeyCode::Enter => {
                    let words = note::line(&self.input.take().unwrap_or_default());
                    if !words.is_empty() {
                        return Wish::Search(words);
                    }
                }
                KeyCode::Backspace => {
                    t.pop();
                }
                KeyCode::Char('u') if ctrl => t.clear(),
                KeyCode::Char(c) if !ctrl => t.push(c),
                _ => {}
            }
            return Wish::Nothing;
        }
        let last = self.rows().len().saturating_sub(1);
        match k.code {
            KeyCode::Char('q') => return Wish::Quit,
            KeyCode::Down => self.sel = (self.sel + 1).min(last),
            KeyCode::Up => self.sel = self.sel.saturating_sub(1),
            KeyCode::Char('n') if ctrl => self.sel = (self.sel + 1).min(last),
            KeyCode::Char('p') if ctrl => self.sel = self.sel.saturating_sub(1),
            KeyCode::Home => self.sel = 0,
            KeyCode::End => self.sel = last,
            KeyCode::PageDown | KeyCode::Char(' ') => self.scroll = self.scroll.saturating_add(8),
            KeyCode::PageUp => self.scroll = self.scroll.saturating_sub(8),
            // The number in the answer goes to its source.
            KeyCode::Char(c @ '1'..='9') => {
                let n = c.to_digit(10);
                if let Some(at) = self.note.sources.iter().position(|s| Some(s.n) == n) {
                    self.sel = at;
                }
            }
            KeyCode::Enter => return self.open(),
            KeyCode::Char('s' | 'k') => return self.keep(),
            KeyCode::Char('x') => return self.drop(),
            KeyCode::Char('/') => self.input = Some(String::new()),
            KeyCode::Char('a') => return Wish::Ask(AGAIN.into()),
            KeyCode::Char('d') => {
                return Wish::Ask(format!("/deep-research {}", self.note.question));
            }
            KeyCode::Char('g') => {
                return Wish::Open(format!(
                    "https://www.google.com/search?q={}",
                    url_encode(&self.note.question)
                ));
            }
            _ => {}
        }
        Wish::Nothing
    }

    pub fn open(&self) -> Wish {
        match self.selected() {
            Some(Row::Source(i)) => {
                let s = &self.note.sources[i];
                Wish::Open(at_quote(&s.url, &s.quote))
            }
            Some(r) => self.url(&r).map_or(Wish::Nothing, Wish::Open),
            None => Wish::Nothing,
        }
    }

    pub fn keep(&self) -> Wish {
        match self.selected() {
            Some(Row::Source(i)) => {
                let s = &self.note.sources[i];
                Wish::Write(note::set_kept(&self.text, s.n, !s.kept))
            }
            Some(Row::Found(i)) => {
                let f = &self.results.found[i];
                Wish::Write(note::add_kept(
                    &self.text,
                    &f.title,
                    &f.url,
                    &f.by.join(", "),
                ))
            }
            None => Wish::Nothing,
        }
    }

    pub fn drop(&mut self) -> Wish {
        match self.selected() {
            Some(Row::Source(i)) => {
                let s = &self.note.sources[i];
                let text = format!("{}\n{}", self.note.answer, self.note.unsure);
                if note::cited(&text).contains(&s.n) {
                    self.msg = format!("the answer needs [{}]: tell Claude why it is wrong", s.n);
                    return Wish::Nothing;
                }
                Wish::Write(note::remove_source(&self.text, s.n))
            }
            Some(Row::Found(i)) => Wish::Drop(self.results.found[i].url.clone()),
            None => Wish::Nothing,
        }
    }
}

/// The address of the page at the sentence: Chrome scrolls to it and marks it.
fn at_quote(url: &str, quote: &str) -> String {
    if url.contains('#') || url.ends_with(".pdf") {
        return url.to_owned();
    }
    let part = quote.split('…').next().unwrap_or_default();
    let words: Vec<&str> = part
        .trim_matches(|c: char| !c.is_alphanumeric())
        .split_whitespace()
        .collect();
    let code = |w: &[&str]| url_encode(&w.join(" ")).replace('-', "%2D");
    match words.len() {
        0..3 => url.to_owned(),
        3..=8 => format!("{url}#:~:text={}", code(&words)),
        n => format!(
            "{url}#:~:text={},{}",
            code(&words[..4]),
            code(&words[n - 4..])
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::search::results::Hit;

    fn press(a: &mut App, c: char) -> Wish {
        a.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE))
    }

    fn code(a: &mut App, c: KeyCode) -> Wish {
        a.key(KeyEvent::new(c, KeyModifiers::NONE))
    }

    fn app() -> App {
        let text = "---\nquestion: q & a\n---\n\n## Answer\n\nYes [1].\n\n## Sources\n\n1. [A](https://a.com/) · exa\n   > one two three\n2. [K](https://k.com) · exa ★\n";
        let mut r = Results::default();
        let hit = |u: &str| Hit {
            title: u.into(),
            url: u.into(),
            text: String::new(),
        };
        r.merge(
            "exa",
            &[
                hit("https://a.com"),
                hit("https://b.com"),
                hit("https://c.com"),
            ],
        );
        let mut a = App::default();
        a.take(text.into(), r, Report::default());
        a
    }

    #[test]
    fn a_page_is_there_once() {
        let a = app();
        assert_eq!(
            a.rows(),
            [Row::Source(0), Row::Source(1), Row::Found(1), Row::Found(2)]
        );
    }

    #[test]
    fn keys() {
        let mut a = app();
        assert_eq!(
            code(&mut a, KeyCode::Enter),
            Wish::Open("https://a.com/#:~:text=one%20two%20three".into())
        );
        assert_eq!(press(&mut a, 'x'), Wish::Nothing);
        assert!(a.msg.contains("[1]"));
        code(&mut a, KeyCode::Down);
        let Wish::Write(t) = press(&mut a, 'x') else {
            panic!()
        };
        assert!(!t.contains("k.com"));
        code(&mut a, KeyCode::Down);
        assert_eq!(press(&mut a, 'x'), Wish::Drop("https://b.com".into()));
        let Wish::Write(t) = press(&mut a, 'k') else {
            panic!()
        };
        assert!(t.contains("3. [https://b.com](https://b.com) · exa ★"));
        press(&mut a, '1');
        assert_eq!(a.sel, 0);
        press(&mut a, '/');
        for c in "x q".chars() {
            press(&mut a, c);
        }
        assert_eq!(code(&mut a, KeyCode::Enter), Wish::Search("x q".into()));
        assert!(a.input.is_none());
        assert_eq!(
            press(&mut a, 'g'),
            Wish::Open("https://www.google.com/search?q=q%20%26%20a".into())
        );
        assert_eq!(press(&mut a, 'd'), Wish::Ask("/deep-research q & a".into()));
        assert_eq!(press(&mut a, 'q'), Wish::Quit);
    }

    #[test]
    fn the_selection_stays_on_its_page() {
        let mut a = app();
        a.sel = 3;
        let Wish::Write(t) = press(&mut a, 'k') else {
            panic!()
        };
        a.take(t, a.results.clone(), Report::default());
        assert_eq!(a.url(&a.rows()[a.sel]).unwrap(), "https://c.com");
        assert_eq!(a.sel, 2);
        a.take(String::new(), Results::default(), Report::default());
        assert_eq!(a.sel, 0);
        assert_eq!(code(&mut a, KeyCode::Enter), Wish::Nothing);
    }

    #[test]
    fn where_the_sentence_is() {
        let long = "“Alpha beta gamma delta epsilon zeta eta theta iota kappa.”";
        assert_eq!(
            at_quote("https://a.com", long),
            "https://a.com#:~:text=Alpha%20beta%20gamma%20delta,eta%20theta%20iota%20kappa"
        );
        assert_eq!(at_quote("https://a.com/x.pdf", long), "https://a.com/x.pdf");
        assert_eq!(at_quote("https://a.com", ""), "https://a.com");
    }
}
