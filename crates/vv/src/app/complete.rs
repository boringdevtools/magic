//! Insert-mode helpers: `Ctrl-n` / `Ctrl-p` word completion and auto-closed pairs.

use super::picker::{Item, clip};
use super::popup::wipe;
use super::{App, Focus, Mode, symbols};
use crate::hl::Lang;
use palette_edit::{Cmd, Motion};
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};

const MAX_WORDS: usize = 100_000;
const MAX_ITEMS: usize = 100;
const ROWS: usize = 8;
const MAX_W: usize = 40;
const PAIRS: [(char, char); 6] = [
    ('(', ')'),
    ('[', ']'),
    ('{', '}'),
    ('"', '"'),
    ('\'', '\''),
    ('`', '`'),
];

type At = (PathBuf, u64, (usize, usize));

pub(super) struct Completion {
    prefix: String,
    items: Vec<String>,
    seen: HashSet<String>,
    sel: Option<usize>,
    /// The candidate is in the buffer as the last undo group.
    inserted: bool,
    /// Buffer, revision and cursor the popup belongs to; anything else makes it stale.
    at: At,
    /// Project symbols still coming in.
    rx: Option<Receiver<Vec<Item>>>,
    cancel: Arc<AtomicBool>,
}

impl Completion {
    fn add(&mut self, word: &str) {
        if self.items.len() < MAX_ITEMS
            && word.len() > self.prefix.len()
            && word.starts_with(&self.prefix)
            && !self.seen.contains(word)
        {
            self.seen.insert(word.to_string());
            self.items.push(word.to_string());
        }
    }
}

impl Drop for Completion {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl App {
    fn edit(&mut self, c: Cmd) {
        let now = self.now();
        if let Some(b) = self.current_mut() {
            b.run(c, now);
        }
    }

    /// The characters before and after the cursor, and the text before it.
    fn around(&self) -> Option<(&str, Option<char>, Option<char>)> {
        let b = self.current()?;
        let sel = b.editor.sel();
        if !sel.is_empty() || b.read_only {
            return None;
        }
        let line = b.editor.buffer().line(sel.head.line);
        let (before, after) = line.split_at_checked(sel.head.col)?;
        Some((before, before.chars().next_back(), after.chars().next()))
    }

    fn rust(&self) -> bool {
        self.current()
            .is_some_and(|b| Lang::from_path(&b.path) == Some(Lang::Rust))
    }

    /// Typed `ch`: step over an existing closer or insert a pair. False = type it as usual.
    pub(super) fn auto_pair(&mut self, ch: char) -> bool {
        // In Rust `'` is mostly a lifetime or a label: never paired.
        if ch == '\'' && self.rust() {
            return false;
        }
        let Some((_, prev, next)) = self.around() else {
            return false;
        };
        if next == Some(ch) && PAIRS.iter().any(|p| p.1 == ch) {
            self.edit(Cmd::Move(Motion::Right, false));
            return true;
        }
        let Some(&(open, close)) = PAIRS.iter().find(|p| p.0 == ch) else {
            return false;
        };
        if open == close {
            let word = |c: char| c.is_alphanumeric() || c == '_' || c == '\\' || c == ch;
            if prev.is_some_and(word) {
                return false;
            }
        }
        self.edit(Cmd::Insert(format!("{open}{close}")));
        self.edit(Cmd::Move(Motion::Left, false));
        true
    }

    /// Backspace inside an empty pair removes both (one undo step).
    pub(super) fn auto_unpair(&mut self) -> bool {
        let Some((_, Some(prev), Some(next))) = self.around() else {
            return false;
        };
        if !PAIRS.contains(&(prev, next)) || (prev == '\'' && self.rust()) {
            return false;
        }
        self.edit(Cmd::Move(Motion::Right, false));
        self.edit(Cmd::Backspace);
        self.edit(Cmd::Backspace);
        true
    }

    fn here_at(&self) -> Option<At> {
        let b = self.current()?;
        Some((b.path.clone(), b.editor.rev(), b.editor.cursor_chars()))
    }

    fn inserting(&self) -> bool {
        self.focus == Focus::Editor
            && self.vim.mode == Mode::Insert
            && self.vim.bar.is_none()
            && self.overlay.is_none()
            && !self.leader
    }

    /// The popup, unless something moved the cursor or changed the text meanwhile.
    fn live_completion(&mut self) -> Option<Completion> {
        let c = self.completion.take()?;
        (self.inserting() && self.here_at().as_ref() == Some(&c.at)).then_some(c)
    }

    /// True = the key belonged to completion. Any other key accepts and goes on.
    pub(super) fn complete_key(&mut self, k: KeyEvent) -> bool {
        let live = self.live_completion();
        if !self.inserting() {
            return false;
        }
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        match k.code {
            KeyCode::Char(c @ ('n' | 'p')) if ctrl => {
                let fwd = c == 'n';
                match live {
                    Some(mut comp) => {
                        let n = comp.items.len();
                        if n > 0 {
                            let i = comp
                                .sel
                                .map_or(0, |i| (i + if fwd { 1 } else { n - 1 }) % n);
                            self.choose(&mut comp, i);
                        }
                        self.completion = Some(comp);
                    }
                    None => self.start_completion(fwd),
                }
                true
            }
            KeyCode::Char('e') if ctrl && live.is_some() => {
                if live.is_some_and(|c| c.inserted) {
                    self.edit(Cmd::Undo);
                }
                true
            }
            _ => false,
        }
    }

    fn start_completion(&mut self, fwd: bool) {
        let Some(b) = self.current().filter(|b| !b.read_only) else {
            return;
        };
        let extra = symbols::word_chars(&b.path, b.editor.buffer().line(0));
        let is = move |c: char| c.is_alphanumeric() || c == '_' || extra.contains(&c);
        let Some((before, ..)) = self.around() else {
            return;
        };
        let start = before
            .char_indices()
            .rev()
            .take_while(|&(_, c)| is(c))
            .last()
            .map_or(before.len(), |(i, _)| i);
        let prefix = before[start..].to_string();
        let Some(at) = self.here_at().filter(|_| !prefix.is_empty()) else {
            self.msg = "no completions".into();
            return;
        };
        let line = at.2.0;
        let mut comp = Completion {
            prefix,
            items: Vec::new(),
            seen: HashSet::new(),
            sel: None,
            inserted: false,
            at,
            rx: None,
            cancel: Arc::new(AtomicBool::new(false)),
        };
        // Current buffer outward from the cursor line, then the others.
        let current = self.current().into_iter().flat_map(|b| {
            let lines = b.editor.buffer().lines();
            (0..lines.len()).flat_map(move |d| {
                let up = line.checked_sub(d);
                let down = Some(line + d).filter(|&l| d > 0 && l < lines.len());
                up.into_iter().chain(down).map(|l| lines[l].as_str())
            })
        });
        let others = self
            .bufs
            .iter()
            .enumerate()
            .filter(|&(i, b)| i != self.cur && !b.read_only)
            .flat_map(|(_, b)| b.editor.buffer().lines().iter().map(String::as_str));
        current
            .chain(others)
            .flat_map(|l| l.split(|c| !is(c)).filter(|w| !w.is_empty()))
            .take(MAX_WORDS)
            .for_each(|w| comp.add(w));
        let open = self.bufs.iter().map(|b| b.path.clone()).collect();
        comp.rx = Some(symbols::scan(
            self.root.clone(),
            open,
            None,
            comp.cancel.clone(),
        ));
        if !comp.items.is_empty() {
            let i = if fwd { 0 } else { comp.items.len() - 1 };
            self.choose(&mut comp, i);
        }
        self.completion = Some(comp);
    }

    /// Put candidate `i` in place of the one inserted before.
    fn choose(&mut self, c: &mut Completion, i: usize) {
        if c.inserted {
            self.edit(Cmd::Undo);
        }
        // A cursor move seals the undo group, so undo only takes back the candidate.
        self.edit(Cmd::Move(Motion::Left, false));
        self.edit(Cmd::Move(Motion::Right, false));
        let rev = self.current().map(|b| b.editor.rev());
        self.edit(Cmd::Insert(c.items[i][c.prefix.len()..].to_string()));
        c.inserted = rev != self.current().map(|b| b.editor.rev());
        c.sel = Some(i);
        if let Some(at) = self.here_at() {
            c.at = at;
        }
    }

    /// Take in project symbols.
    pub(super) fn completion_tick(&mut self) -> bool {
        if self.completion.as_ref().is_none_or(|c| c.rx.is_none()) {
            return false;
        }
        let Some(mut c) = self.live_completion() else {
            return true;
        };
        let n = c.items.len();
        while let Some(rx) = &c.rx {
            match rx.try_recv() {
                Ok(items) => items.iter().for_each(|i| c.add(&i.key)),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => c.rx = None,
            }
        }
        let changed = c.items.len() != n;
        if c.sel.is_none() && !c.items.is_empty() {
            self.choose(&mut c, 0);
        }
        if c.items.is_empty() && c.rx.is_none() {
            self.msg = "no completions".into();
            return true;
        }
        self.completion = Some(c);
        changed
    }

    /// Popup at the cursor cell (`x`, `y`), inside the editor area `r`.
    pub(super) fn draw_completion(&self, f: &mut Frame, r: Rect, x: u16, y: u16) {
        let Some(c) = &self.completion else { return };
        let Some(sel) = c.sel else { return };
        if !self.inserting() || self.here_at().as_ref() != Some(&c.at) {
            return;
        }
        let below = r.bottom().saturating_sub(y + 1);
        let above = y.saturating_sub(r.y);
        let want = c.items.len().min(ROWS) as u16;
        let h = want.min(below.max(above));
        if h == 0 {
            return;
        }
        let top = if h <= below { y + 1 } else { y - h };
        let longest = c.items.iter().map(|s| Span::raw(s.as_str()).width()).max();
        let w = ((longest.unwrap_or(0).min(MAX_W) + 2) as u16).min(r.width);
        let word = Span::raw(c.items[sel].as_str()).width() as u16;
        let left = x.saturating_sub(word + 1).min(r.right() - w).max(r.x);
        let st = self.styles;
        let first = (sel + 1).saturating_sub(h as usize);
        let lines: Vec<Line> = c
            .items
            .iter()
            .enumerate()
            .skip(first)
            .take(h as usize)
            .map(|(i, s)| {
                let style = if i == sel { st.sel } else { st.surface };
                // One cell of padding.
                let text = format!(" {}", clip(s, (w as usize).saturating_sub(2)));
                // Padded to the popup's width so the background covers the row.
                let pad = (w as usize).saturating_sub(Span::raw(text.as_str()).width());
                Line::styled(text + &" ".repeat(pad), style)
            })
            .collect();
        let area = Rect::new(left, top, w, h);
        wipe(f, area, st.surface);
        f.render_widget(Paragraph::new(lines), area);
    }
}
