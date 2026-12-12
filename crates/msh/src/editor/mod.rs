use crate::atuin::Pick;
use crate::complete::Complete;
use crate::history::{self, History};
use crate::prompt::PromptText;
use crate::prompt::git::GitCounts;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use std::io::{self, Write};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

pub mod buffer;
pub mod menu;
pub mod render;
pub mod search;

use buffer::{Action, Buffer};
use menu::{Completion, Menu};
use render::{Frame, Style};
use search::{Search, Step};

pub enum Msg {
    Git { generation: u64, counts: GitCounts },
    Commands(Arc<Vec<String>>),
}

pub enum Read {
    Line(String),
    Eof,
    Interrupted,
}

/// Ctrl-R hand-off: buffer text → pick.
pub type SearchFn<'a> = dyn FnMut(&str) -> Option<Pick> + 'a;

pub struct ReadCx<'a> {
    pub prompt: &'a dyn Fn(u16) -> PromptText,
    pub history: &'a History,
    pub complete: &'a mut dyn Complete,
    pub rx: &'a Receiver<Msg>,
    pub generation: u64,
    /// Ctrl-R hand-off (atuin): called with the buffer; `None` keeps the own search.
    pub search: Option<&'a mut SearchFn<'a>>,
}

pub trait LineReader {
    fn read_line(&mut self, cx: &mut ReadCx<'_>) -> io::Result<Read>;
    /// How long to wait for this prompt's git counts (0 = none pending).
    fn set_git_wait(&mut self, _d: Duration) {}
    /// Handler for worker messages (see `Editor::on_msg`).
    fn set_on_msg(&mut self, _f: Box<dyn FnMut(Msg) -> bool>) {}
    /// `MSH_EXIT_AT_PROMPT=1` was honoured: the `Eof` means "exit 0".
    fn exit_at_prompt(&self) -> bool {
        false
    }
}

/// The raw-mode line editor (crossterm events, D8 loop).
pub struct Editor {
    /// How long after the prompt a `Msg::Git` of this generation is awaited with `poll(10 ms)`; then
    /// reads block. T9 sets it from `prompt.git_timeout_ms` (0 outside a repo).
    pub git_wait: Duration,
    /// T9 hook: gets every message except stale `Git` ones (store counts for the prompt closure,
    /// commands for the completer); `true` = repaint the prompt.
    pub on_msg: Box<dyn FnMut(Msg) -> bool>,
    /// `MSH_EXIT_AT_PROMPT=1`: return `Eof` right after the first prompt is flushed.
    pub exit_at_prompt: bool,
    kill: String,
}

impl Default for Editor {
    fn default() -> Editor {
        Editor {
            git_wait: Duration::from_millis(200),
            on_msg: Box::new(|_| false),
            exit_at_prompt: false,
            kill: String::new(),
        }
    }
}

/// One `read_line` call: buffer, open menu or search, history position, last painted frame.
struct Session<'h> {
    buf: Buffer,
    menu: Option<(Menu, usize, usize)>, // menu, start and length of the inserted text
    search: Option<Search>,
    nav: Option<(String, usize, String)>, // prefix, matches skipped, buffer before Up
    prompt: PromptText,
    frame: Frame,
    width: u16,
    lines: &'h [String],
}

impl Session<'_> {
    fn hint(&self) -> &str {
        if self.menu.is_some() || self.search.is_some() || self.buf.cursor < self.buf.text.len() {
            return "";
        }
        history::suggest(self.lines, &self.buf.text).map_or("", |s| &s[self.buf.text.len()..])
    }

    fn next_frame(&self, done: bool) -> Frame {
        let (hint, below) = match (&self.search, &self.menu) {
            _ if done => (String::new(), Vec::new()),
            (Some(s), _) => (String::new(), vec![(s.status(self.lines), Style::Plain)]),
            (_, Some((m, ..))) => (String::new(), m.rows()),
            _ => (self.hint().to_string(), Vec::new()),
        };
        let cursor = if done {
            self.buf.text.len()
        } else {
            self.buf.cursor
        };
        let text = match &self.search {
            Some(s) if !done => s.found(self.lines).unwrap_or(&s.saved.0),
            _ => &self.buf.text,
        };
        let cursor = if self.search.is_some() && !done {
            text.len()
        } else {
            cursor
        };
        render::layout(&self.prompt, text, cursor, &hint, &below, self.width)
    }

    fn paint(&mut self, out: &mut String, done: bool) {
        let next = self.next_frame(done);
        out.push_str(&render::paint(&self.frame, &next));
        self.frame = next;
    }

    /// Up/Down: prefix search through history (prefix = buffer at the first Up).
    fn history(&mut self, older: bool) {
        let (prefix, n, saved) = self.nav.take().unwrap_or_else(|| {
            let t = self.buf.text.clone();
            (t.clone(), usize::MAX, t)
        });
        let pick = |i: usize| history::prefix_iter(self.lines, &prefix).nth(i);
        let n = match (older, n) {
            (true, usize::MAX) => pick(0).map_or(usize::MAX, |_| 0),
            (true, n) => pick(n + 1).map_or(n, |_| n + 1),
            (false, 0 | usize::MAX) => usize::MAX,
            (false, n) => n - 1,
        };
        let text = if n == usize::MAX {
            saved.clone()
        } else {
            pick(n).unwrap_or_default().into()
        };
        self.buf.text = text;
        self.buf.cursor = self.buf.text.len();
        self.nav = Some((prefix, n, saved));
    }

    fn apply(&mut self, c: Completion) {
        if c.start > c.end
            || c.end > self.buf.text.len()
            || !self.buf.text.is_char_boundary(c.start)
        {
            return;
        }
        self.buf.text.replace_range(c.start..c.end, &c.insert);
        self.buf.cursor = c.start + c.insert.len();
        if c.list.len() > 1 {
            self.menu = Some((Menu::new(c.list), c.start, c.insert.len()));
        }
    }

    /// Menu keys; `false` = not handled (the menu is closed and the key goes on).
    fn menu_key(&mut self, k: KeyEvent) -> bool {
        let Some((m, start, len)) = self.menu.as_mut() else {
            return false;
        };
        match k.code {
            KeyCode::Tab | KeyCode::Down => m.next(),
            KeyCode::BackTab | KeyCode::Up => m.prev(),
            KeyCode::Enter | KeyCode::Esc => {
                self.menu = None;
                return true;
            }
            _ => {
                self.menu = None;
                return false;
            }
        }
        let item = m.selected().unwrap_or_default().to_string();
        self.buf.text.replace_range(*start..*start + *len, &item);
        *len = item.len();
        self.buf.cursor = *start + item.len();
        true
    }
}

fn wants_paint(ev: &Event) -> bool {
    !matches!(ev, Event::Key(k) if k.kind == KeyEventKind::Release)
}

impl LineReader for Editor {
    fn set_git_wait(&mut self, d: Duration) {
        self.git_wait = d;
    }

    fn set_on_msg(&mut self, f: Box<dyn FnMut(Msg) -> bool>) {
        self.on_msg = f;
    }

    fn exit_at_prompt(&self) -> bool {
        self.exit_at_prompt
    }

    fn read_line(&mut self, cx: &mut ReadCx<'_>) -> io::Result<Read> {
        let _raw = crate::term::RawGuard::new()?;
        let mut err = io::stderr();
        let width = crossterm::terminal::size().map_or(80, |s| s.0).max(2);
        let lines = cx.history.entries();
        let mut s = Session {
            buf: Buffer::default(),
            menu: None,
            search: None,
            nav: None,
            prompt: (cx.prompt)(width),
            frame: Frame::default(),
            width,
            lines: &lines,
        };
        s.buf.kill = std::mem::take(&mut self.kill);
        // zsh PROMPT_SP: a partial last output line keeps a `%` and the prompt starts on a new row
        let mut out = format!("\x1b[7m%\x1b[0m{}\r\x1b[K", " ".repeat(width as usize - 1));
        s.paint(&mut out, false);
        err.write_all(out.as_bytes())?;
        err.flush()?;
        if self.exit_at_prompt {
            return Ok(Read::Eof);
        }
        let deadline = Instant::now() + self.git_wait;
        let mut pending = !self.git_wait.is_zero();
        let result = loop {
            let mut out = String::new();
            let mut repaint = false;
            loop {
                match cx.rx.try_recv() {
                    Ok(Msg::Git { generation, .. }) if generation != cx.generation => {}
                    Ok(m) => {
                        pending &= !matches!(m, Msg::Git { .. });
                        repaint |= (self.on_msg)(m);
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        pending = false;
                        break;
                    }
                }
            }
            if repaint {
                // flushed now: the read below may block until the next key
                s.prompt = (cx.prompt)(s.width);
                s.paint(&mut out, false);
                err.write_all(std::mem::take(&mut out).as_bytes())?;
                err.flush()?;
            }
            pending &= Instant::now() < deadline;
            let ev = if !pending || event::poll(Duration::from_millis(10))? {
                Some(event::read()?)
            } else {
                None
            };
            let got = ev.is_some();
            let done = match ev {
                Some(ref e) if !wants_paint(e) => None,
                Some(Event::Paste(p)) => {
                    s.menu = None;
                    s.search = None;
                    s.nav = None;
                    s.buf.paste(&p);
                    None
                }
                Some(Event::Resize(w, _)) => {
                    let up = render::rows_above(&s.frame, w);
                    out.push('\r');
                    if up > 0 {
                        out.push_str(&format!("\x1b[{up}A"));
                    }
                    out.push_str("\x1b[J");
                    s.width = w.max(2);
                    s.prompt = (cx.prompt)(s.width);
                    s.frame = Frame::default();
                    None
                }
                Some(Event::Key(k))
                    if is_ctrl_r(&k) && s.search.is_none() && cx.search.is_some() =>
                {
                    let f = cx.search.as_mut().expect("checked");
                    atuin(&mut s, &mut out, &mut err, &mut **f)?
                }
                Some(Event::Key(k)) => key(&mut s, k, &mut out, cx.complete),
                _ => None,
            };
            match done {
                Some(r) => {
                    s.search = None;
                    s.menu = None;
                    s.paint(&mut out, true);
                    // a full last row already moved the cursor to a fresh row
                    let fresh = s
                        .frame
                        .rows
                        .last()
                        .is_some_and(|r| r.soft && r.cells.is_empty());
                    if matches!(r, Read::Interrupted) {
                        out.push_str("^C\r\n");
                    } else if !fresh {
                        out.push_str("\r\n");
                    }
                    err.write_all(out.as_bytes())?;
                    err.flush()?;
                    break r;
                }
                None if got => {
                    s.paint(&mut out, false);
                    err.write_all(out.as_bytes())?;
                    err.flush()?;
                }
                None => {}
            }
        };
        self.kill = std::mem::take(&mut s.buf.kill);
        Ok(result)
    }
}

fn is_ctrl_r(k: &KeyEvent) -> bool {
    k.code == KeyCode::Char('r') && k.modifiers == KeyModifiers::CONTROL
}

/// Ctrl-R through atuin: erase the frame, run it in cooked mode, then repaint from scratch.
fn atuin(
    s: &mut Session<'_>,
    out: &mut String,
    err: &mut impl Write,
    f: &mut SearchFn<'_>,
) -> io::Result<Option<Read>> {
    let up = render::rows_above(&s.frame, s.width);
    out.push('\r');
    if up > 0 {
        out.push_str(&format!("\x1b[{up}A"));
    }
    out.push_str("\x1b[J\x1b[?2004l");
    err.write_all(std::mem::take(out).as_bytes())?;
    err.flush()?;
    let _ = crossterm::terminal::disable_raw_mode();
    let pick = f(&s.buf.text);
    crossterm::terminal::enable_raw_mode()?;
    out.push_str("\x1b[?2004h");
    s.frame = Frame::default();
    s.menu = None;
    s.nav = None;
    let (text, run) = match pick {
        Some(Pick::Run(t)) => (t, true),
        Some(Pick::Edit(t)) => (t, false),
        None => return Ok(None),
    };
    s.buf.text = text;
    s.buf.cursor = s.buf.text.len();
    Ok(run.then(|| Read::Line(s.buf.text.clone())))
}

/// One key; `Some` ends the read.
fn key(s: &mut Session<'_>, k: KeyEvent, out: &mut String, co: &mut dyn Complete) -> Option<Read> {
    if let Some(se) = s.search.as_mut() {
        let step = se.key(k, s.lines);
        if !matches!(step, Step::Continue) {
            s.nav = None;
        }
        match step {
            Step::Continue => return None,
            Step::Cancel => {
                let (t, c) = std::mem::take(&mut se.saved);
                s.buf.text = t;
                s.buf.cursor = c;
                s.search = None;
                return None;
            }
            Step::Accept(t) => {
                s.buf = Buffer {
                    text: t,
                    cursor: 0,
                    kill: std::mem::take(&mut s.buf.kill),
                };
                s.buf.cursor = s.buf.text.len();
                s.search = None;
                return None;
            }
            Step::AcceptThen(t) => {
                s.buf.cursor = t.len();
                s.buf.text = t;
                s.search = None;
            }
        }
    }
    if s.menu_key(k) {
        return None;
    }
    let hint = s.hint().to_string();
    let action = s.buf.key(k, &hint);
    if !matches!(action, Action::HistPrev | Action::HistNext | Action::None) {
        s.nav = None;
    }
    match action {
        Action::Submit => Some(Read::Line(s.buf.text.clone())),
        Action::Eof => Some(Read::Eof),
        Action::Interrupted => Some(Read::Interrupted),
        Action::Clear => {
            out.push_str("\x1b[H\x1b[2J");
            s.frame = Frame::default();
            None
        }
        Action::HistPrev => {
            s.history(true);
            None
        }
        Action::HistNext => {
            s.history(false);
            None
        }
        Action::Search => {
            s.search = Some(Search::new(s.buf.text.clone(), s.buf.cursor));
            None
        }
        Action::Complete => {
            s.apply(Completion::from(co.complete(&s.buf.text, s.buf.cursor)));
            None
        }
        Action::Edit | Action::None => None,
    }
}
