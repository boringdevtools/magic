//! Key table, which-key popup (Space), full help (`?` / `Space ?` / F1) and the start screen.

use super::picker::clip;
use super::popup::popup;
use super::style::Styles;
use super::{App, Overlay};
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::{Position, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

/// `(section, keys, description)`; keys starting with `Space ` form the which-key popup.
type Key = (&'static str, &'static str, &'static str);

const KEYS: &[Key] = &[
    ("General", "F1", "help (? in tree)"),
    ("General", "Ctrl-s", "save"),
    ("General", "Ctrl-q", "quit (twice if unsaved)"),
    ("General", "Tab", "switch tree / editor"),
    ("General", "Ctrl-h / Ctrl-l", "focus tree / editor"),
    ("General", "?", "help (tree)"),
    ("Leader", "Space e", "toggle tree"),
    ("Leader", "Space w", "toggle line wrap"),
    ("Leader", "Space f", "find file"),
    ("Leader", "Space /", "grep"),
    ("Leader", "Space b", "buffers"),
    ("Leader", "Space x", "close buffer"),
    ("Leader", "Space s", "file symbols"),
    ("Leader", "Space S", "project symbols"),
    ("Leader", "Space R", "project replace"),
    ("Leader", "Space r", "run task"),
    ("Leader", "Space g", "git changes"),
    ("Leader", "Space c", "changed files"),
    ("Leader", "Space h", "preview hunk"),
    ("Leader", "Space u", "revert hunk"),
    ("Leader", "Space B", "blame line"),
    ("Leader", "Space ?", "help"),
    ("Tree", "j / k", "down / up"),
    ("Tree", "h / l", "collapse, parent / expand, open"),
    ("Tree", "Enter", "open, toggle directory"),
    ("Tree", "a / r / d / c", "new / rename / delete / copy"),
    ("Tree", "R", "refresh"),
    ("Tree", ".", "show hidden files"),
    ("Tree", "q", "quit"),
    ("Pickers", "Up / Down", "select"),
    ("Pickers", "Ctrl-p / Ctrl-n", "select"),
    ("Pickers", "Enter / Esc", "open / close"),
    ("Navigate", "H / L", "previous / next buffer"),
    ("Navigate", "gd", "go to definition"),
    ("Navigate", "gr", "references"),
    ("Navigate", "Ctrl-o / Ctrl-i", "jump back / forward"),
    ("Navigate", "]c / [c", "next / previous hunk"),
    ("Motion", "h j k l, arrows", "left, down, up, right"),
    ("Motion", "w b e W B E", "words"),
    ("Motion", "0 ^ $, Home / End", "line start, first char, end"),
    ("Motion", "gg / G", "first / last line"),
    ("Motion", "{ } %", "paragraph, matching bracket"),
    ("Motion", "f F t T ; ,", "find in line, repeat"),
    ("Motion", "1-9", "count"),
    ("Motion", "Ctrl-d / Ctrl-u", "half page down / up"),
    ("Motion", "Ctrl-f / Ctrl-b", "page down / up"),
    ("Motion", "PgUp / PgDn", "page up / down"),
    ("Motion", "zz zt zb", "line to middle, top, bottom"),
    ("Motion", "* / #", "search word forward / back"),
    ("Motion", "/  n / N", "search, next / previous"),
    ("Edit", "i a I A o O", "insert"),
    ("Edit", "d c y > <", "operator + motion"),
    ("Edit", "dd cc yy >> <<", "operator on lines"),
    ("Edit", "iw aw iW ip ap it at", "objects: word, para, tag"),
    ("Edit", "i\" a\" i' a' i` a`", "objects: quotes"),
    ("Edit", "i( a[ i{ a< ib aB", "objects: brackets"),
    ("Edit", "D C Y", "to end of line, yank line"),
    ("Edit", "x X J ~ r s S", "delete, join, case, subst"),
    ("Edit", "p / P", "paste after / before"),
    ("Edit", "\"+ / \"*", "use the clipboard (\"+p)"),
    ("Edit", "u / Ctrl-r", "undo / redo"),
    ("Edit", ".", "repeat change"),
    ("Edit", "gcc", "toggle comment"),
    ("Visual", "v / V", "characters / lines"),
    ("Visual", "Shift+arrows, mouse drag", "select"),
    ("Visual", "Ctrl-c / y", "copy to the clipboard"),
    ("Visual", "o", "other end"),
    ("Visual", "d x c s y > < u U ~", "operate on selection"),
    ("Visual", "p / P", "replace with register"),
    ("Visual", "J", "join lines"),
    ("Visual", ":", "command on the lines"),
    ("Visual", "gc", "toggle comment"),
    ("Insert", "Esc", "normal mode"),
    ("Insert", "Enter", "new line, auto-indented"),
    ("Insert", "( [ { \" ' `", "auto-closed pairs"),
    ("Insert", "Ctrl-n / Ctrl-p", "complete word"),
    ("Insert", "Ctrl-e", "drop the completion"),
    ("Output", "Tab", "focus output pane, leave it"),
    ("Output", "j / k, PgUp / PgDn", "scroll"),
    ("Output", "gg / G", "top / bottom (follow)"),
    ("Output", "Enter", "open path:line[:col]"),
    ("Output", "Ctrl-c", "kill the job"),
    ("Output", "Esc / q", "close, kill the job"),
    ("Commands", ":w / :w!", "save / overwrite disk changes"),
    ("Commands", ":q / :q!", "close / discard"),
    ("Commands", ":wq / :x", "save and close"),
    ("Commands", ":wq! / :x!", "overwrite and close"),
    ("Commands", ":e <path>", "open file"),
    ("Commands", ":<n>", "go to line"),
    ("Commands", ":s / :%s", "substitute (flags g i)"),
    ("Commands", ":noh", "clear search highlight"),
    ("Commands", ":set <opt>", "rnu nornu wrap nowrap"),
    ("Commands", ":!cmd", "run command"),
];

/// `(keys, short description)`: the two columns of the start screen.
const START_KEYS: [[(&str, &str); 3]; 2] = [
    [
        ("Space f", "find file"),
        ("Space /", "grep"),
        ("Space e", "toggle tree"),
    ],
    [("Space r", "run task"), ("F1", "help"), ("Ctrl-q", "quit")],
];

const GAP: usize = 3;

/// Full-help state.
#[derive(Debug, Clone, Default)]
pub struct Help {
    filter: String,
    scroll: usize,
    /// Rows shown by the last draw, and the furthest scroll it allows.
    page: usize,
    max: usize,
}

#[derive(Clone, Copy)]
enum Row {
    Blank,
    Head(&'static str),
    Key(&'static str, &'static str),
}

/// Group headings and key rows that match `filter`; groups without a hit are left out.
fn rows(filter: &str) -> Vec<Row> {
    let want = filter.to_lowercase();
    let mut out = Vec::new();
    let mut last = "";
    for &(section, keys, desc) in KEYS {
        if !format!("{keys} {desc}").to_lowercase().contains(&want) {
            continue;
        }
        if section != last {
            if !last.is_empty() {
                out.push(Row::Blank);
            }
            out.push(Row::Head(section));
            last = section;
        }
        out.push(Row::Key(keys, desc));
    }
    out
}

struct Column {
    rows: Vec<Row>,
    keys: usize,
    width: usize,
}

/// `rows` split into `n` newspaper columns; a heading never ends a column.
fn flow(rows: &[Row], n: usize) -> Vec<Column> {
    let per = rows.len().div_ceil(n).max(1);
    let mut rest = rows;
    let mut out = Vec::new();
    for i in 0..n {
        let mut take = if i + 1 == n {
            rest.len()
        } else {
            per.min(rest.len())
        };
        if take < rest.len() && matches!(rest[..take].last(), Some(Row::Head(_))) {
            take -= 1;
        }
        let (mut col, tail) = rest.split_at(take);
        rest = tail;
        if let [Row::Blank, after @ ..] = col {
            col = after;
        }
        let keys = col
            .iter()
            .map(|r| match r {
                Row::Key(k, _) => k.len(),
                _ => 0,
            })
            .max()
            .unwrap_or(0);
        let width = col
            .iter()
            .map(|r| match r {
                Row::Key(_, d) => keys + 2 + d.len(),
                Row::Head(h) => h.len(),
                Row::Blank => 0,
            })
            .max()
            .unwrap_or(0);
        out.push(Column {
            rows: col.to_vec(),
            keys,
            width,
        });
    }
    out
}

/// Two columns from about 90 terminal cells, three when really wide; the widest give way
/// (descriptions get clipped) until all fit.
fn columns(rows: &[Row], width: usize) -> Vec<Column> {
    let n = match width {
        150.. => 3,
        84.. => 2,
        _ => 1,
    };
    let mut cols = flow(rows, n);
    let room = width.saturating_sub(GAP * (n - 1));
    while cols.iter().map(|c| c.width).sum::<usize>() > room {
        let Some(widest) = cols.iter_mut().max_by_key(|c| c.width) else {
            break;
        };
        widest.width -= 1;
    }
    cols
}

/// `d` in at most `width` cells, ending in `…` when cut.
fn ellipsis(d: &str, width: usize) -> String {
    if Span::raw(d).width() <= width {
        d.to_string()
    } else if width == 0 {
        String::new()
    } else {
        clip(d, width - 1) + "…"
    }
}

fn grid_line(cols: &[Column], y: usize, st: &Styles) -> Line<'static> {
    let mut spans = Vec::new();
    for c in cols {
        let (cells, used) = match c.rows.get(y) {
            Some(&Row::Head(h)) => (vec![Span::styled(h, st.bold)], h.len()),
            Some(&Row::Key(k, d)) => {
                let d = ellipsis(d, c.width.saturating_sub(c.keys + 2));
                let used = c.keys + 2 + Span::raw(d.as_str()).width();
                (
                    vec![
                        Span::styled(format!("{k:<w$}", w = c.keys + 2), st.accent),
                        Span::styled(d, st.muted),
                    ],
                    used,
                )
            }
            _ => (Vec::new(), 0),
        };
        spans.extend(cells);
        spans.push(Span::raw(" ".repeat(c.width.saturating_sub(used) + GAP)));
    }
    Line::from(spans)
}

impl App {
    pub(super) fn open_help(&mut self) {
        self.leader = false;
        self.overlay = Some(Overlay::Help(Help::default()));
    }

    pub(super) fn help_key(&mut self, k: KeyEvent) {
        let Some(Overlay::Help(h)) = &mut self.overlay else {
            return;
        };
        let page = h.page.max(1);
        let typing = !h.filter.is_empty();
        let chord = k
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        let to = match k.code {
            KeyCode::Esc if typing => {
                h.filter.clear();
                0
            }
            KeyCode::Esc => {
                self.overlay = None;
                return;
            }
            KeyCode::Char('q') if !typing => {
                self.overlay = None;
                return;
            }
            KeyCode::Char('j') if !typing => h.scroll + 1,
            KeyCode::Char('k') if !typing => h.scroll.saturating_sub(1),
            KeyCode::Down => h.scroll + 1,
            KeyCode::Up => h.scroll.saturating_sub(1),
            KeyCode::PageDown => h.scroll + page,
            KeyCode::PageUp => h.scroll.saturating_sub(page),
            // Terminals send Backspace as Ctrl-h.
            KeyCode::Char('h') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                h.filter.pop();
                0
            }
            KeyCode::Backspace => {
                h.filter.pop();
                0
            }
            KeyCode::Char(c) if !chord => {
                h.filter.push(c);
                0
            }
            _ => h.scroll,
        };
        // A new filter starts at the top; its length is known at the next draw.
        h.scroll = to.min(h.max.max(h.scroll));
    }

    /// Which-key popup or full help over `body` (everything above the status line).
    pub(super) fn draw_help(&mut self, f: &mut Frame, body: Rect) {
        let st = self.styles;
        if let Some(Overlay::Help(h)) = &mut self.overlay {
            let hints = if h.filter.is_empty() {
                "type to filter  j/k PgUp/PgDn scroll  Esc/q close"
            } else {
                "Up/Down scroll  Backspace edit  Esc clear"
            };
            let r = popup(f, &st, body, "Keys", hints);
            let all = rows(&h.filter);
            let cols = columns(&all, r.width as usize);
            let height = cols.iter().map(|c| c.rows.len()).max().unwrap_or(0);
            h.page = (r.height as usize).saturating_sub(1);
            h.max = height.saturating_sub(h.page.max(1));
            h.scroll = h.scroll.min(h.max);
            let mut lines = vec![Line::from(vec![
                Span::styled("> ", st.accent),
                Span::raw(h.filter.clone()),
            ])];
            if all.is_empty() {
                lines.push(Span::styled("no match", st.muted).into());
            }
            lines.extend(
                (h.scroll..height.min(h.scroll + h.page)).map(|y| grid_line(&cols, y, &st)),
            );
            f.render_widget(Paragraph::new(lines), r);
            if r.width > 0 && r.height > 0 {
                let x = 2 + Span::raw(h.filter.as_str()).width() as u16;
                f.set_cursor_position(Position::new(r.x + x.min(r.width - 1), r.y));
            }
        } else if self.leader && self.overlay.is_none() {
            let chords: Vec<(&str, &str)> = KEYS
                .iter()
                .filter_map(|&(_, k, d)| Some((k.strip_prefix("Space ")?, d)))
                .collect();
            let desc = chords.iter().map(|(_, d)| d.len()).max().unwrap_or(0);
            let col = desc + 2 + GAP;
            // Border and padding take 4 cells.
            let inner = (body.width as usize).saturating_sub(4);
            let cols = ((inner + GAP) / col).clamp(1, chords.len());
            let per_col = chords.len().div_ceil(cols);
            let h = (per_col as u16).saturating_add(2).min(body.height);
            let r = Rect::new(body.x, body.bottom() - h, body.width, h);
            let r = popup(f, &st, r, "Space", "Esc cancel");
            let lines: Vec<Line> = (0..per_col)
                .map(|row| {
                    let mut spans = Vec::new();
                    for (key, d) in chords.iter().skip(row).step_by(per_col) {
                        spans.push(Span::styled(format!("{key} "), st.accent));
                        spans.push(Span::styled(format!("{d:<w$}", w = desc + GAP), st.muted));
                    }
                    Line::from(spans)
                })
                .collect();
            f.render_widget(Paragraph::new(lines), r);
        }
    }

    /// Shown in the editor area while no buffer is open: one centred block.
    pub(super) fn draw_start(&self, f: &mut Frame, r: Rect) {
        let st = self.styles;
        let (w, h) = (r.width as usize, r.height as usize);
        let version = concat!("vv ", env!("CARGO_PKG_VERSION"));

        // Key columns: two side by side with a margin to spare, else one.
        let pad = |col: &[(&str, &str)]| {
            let keys = col.iter().map(|(k, _)| k.len()).max().unwrap_or(0);
            let desc = col.iter().map(|(_, d)| d.len()).max().unwrap_or(0);
            (keys, keys + 2 + desc)
        };
        let cell = |(k, d): (&'static str, &str), keys: usize| {
            [
                Span::styled(format!("{k:<keys$}  "), st.accent),
                Span::styled(d.to_string(), st.muted),
            ]
        };
        let [left, right] = START_KEYS;
        let ((lk, lw), (rk, rw)) = (pad(&left), pad(&right));
        let keys: Vec<Line> = if lw + GAP + rw + 4 <= w {
            left.iter()
                .zip(right)
                .map(|(&a, b)| {
                    let mut spans = cell(a, lk).to_vec();
                    spans.push(Span::raw(" ".repeat(lw - lk - 2 - a.1.len() + GAP)));
                    spans.extend(cell(b, rk));
                    Line::from(spans)
                })
                .collect()
        } else {
            let all: Vec<_> = left.iter().chain(&right).copied().collect();
            let k = pad(&all).0;
            all.iter()
                .map(|&a| Line::from(cell(a, k).to_vec()))
                .collect()
        };

        // Recent files, as many as fit below the rest; keys 1-9 open them.
        let fixed = 4 + keys.len();
        let room = h.saturating_sub(fixed + 2).min(9);
        let recent: Vec<Line> = self
            .recent
            .iter()
            .take(room)
            .enumerate()
            .map(|(i, p)| {
                let p = p.strip_prefix(&self.root).unwrap_or(p);
                let name = p
                    .file_name()
                    .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                let mut dir = p.display().to_string();
                dir.truncate(dir.len().saturating_sub(name.len()));
                // A long directory loses its front, never the file name.
                let room = w.saturating_sub(2 + Span::raw(name.as_str()).width());
                if Span::raw(dir.as_str()).width() > room {
                    let mut tail = dir.as_str();
                    while !tail.is_empty() && Span::raw(tail).width() + 1 > room {
                        let mut c = tail.chars();
                        c.next();
                        tail = c.as_str();
                    }
                    dir = if room == 0 {
                        String::new()
                    } else {
                        format!("…{tail}")
                    };
                }
                Line::from(vec![
                    Span::styled(format!("{} ", i + 1), st.accent),
                    Span::styled(clip(&dir, w), st.muted),
                    Span::raw(clip(&name, w)),
                ])
            })
            .collect();

        let body_w = keys.iter().chain(&recent).map(Line::width).max();
        let block = body_w.unwrap_or(0).max(version.len()).min(w);
        let indent = |line: Line<'static>, by: usize| {
            let mut spans = vec![Span::raw(" ".repeat(by))];
            spans.extend(line.spans);
            Line::from(spans)
        };
        let mid = |line: Line<'static>| {
            let by = block.saturating_sub(line.width()) / 2;
            indent(line, by)
        };
        let mut lines = vec![
            mid(Span::styled(r"\ /\ / ", st.accent).into()),
            mid(Span::styled(r" \_/\_/", st.accent).into()),
            mid(Span::styled(version, st.muted).into()),
            Line::default(),
        ];
        lines.extend(keys);
        if !recent.is_empty() {
            lines.push(Line::default());
            lines.push(Span::styled("recent", st.bold).into());
            lines.extend(recent);
        }
        let x = (w - block) / 2;
        let y = h.saturating_sub(lines.len()) / 2;
        let lines: Vec<Line> = lines.into_iter().map(|l| indent(l, x)).collect();
        let at = Rect::new(r.x, r.y + y as u16, r.width, r.height - y as u16);
        f.render_widget(Paragraph::new(lines), at);
    }
}
