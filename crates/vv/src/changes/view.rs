//! Rendering of the changes TUI: pure `App` -> ratatui frame.

use super::app::{App, Confirm, Focus, Mode};
use super::repo::{Kind, Op};
use crate::app::{Styles, pick_lang, popup, tint, wipe};
use crate::hl::{self, Tok};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph};
use std::cell::RefCell;
use std::ops::Range;
use std::path::Path;
use std::rc::Rc;

/// Lines lexed above the window, so strings and comments opened there still count.
const LOOKBACK: usize = 200;

pub fn letter(k: &Kind) -> char {
    match k {
        Kind::Modified => 'M',
        Kind::Added => 'A',
        Kind::Deleted => 'D',
        Kind::Renamed { .. } => 'R',
        Kind::TypeChange => 'T',
        Kind::Untracked => 'U',
        Kind::Conflicted => '!',
    }
}

fn letter_style(k: &Kind, st: &Styles) -> Style {
    match k {
        Kind::Modified | Kind::TypeChange => st.warn,
        Kind::Added | Kind::Untracked => st.ok,
        Kind::Deleted | Kind::Conflicted => st.danger,
        Kind::Renamed { .. } => st.accent,
    }
}

/// One shown line of the diff lane.
#[derive(Clone)]
enum Row<S> {
    Info(S),
    Hunk(S),
    Code {
        old: Option<u32>,
        new: Option<u32>,
        /// `+`, `-`, blank; two columns in a combined diff; empty for plain content.
        sign: S,
        text: S,
    },
}

impl<S: Clone> Row<S> {
    fn map<T>(&self, f: impl Fn(S) -> T) -> Row<T> {
        match self.clone() {
            Row::Info(s) => Row::Info(f(s)),
            Row::Hunk(s) => Row::Hunk(f(s)),
            Row::Code {
                old,
                new,
                sign,
                text,
            } => Row::Code {
                old,
                new,
                sign: f(sign),
                text: f(text),
            },
        }
    }
}

/// The rows of the last drawn diff, so a frame costs its window, not the diff.
#[derive(Default)]
struct Parsed {
    diff: String,
    rows: Vec<Row<Range<usize>>>,
    /// Largest line number.
    max: u32,
}

thread_local! {
    static PARSED: RefCell<Rc<Parsed>> = RefCell::default();
    #[cfg(test)]
    static PARSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn parsed(diff: &str) -> Rc<Parsed> {
    PARSED.with_borrow_mut(|p| {
        // A plain byte compare: cheap next to parsing, and never stale.
        if p.diff != diff {
            #[cfg(test)]
            PARSES.set(PARSES.get() + 1);
            let range = |s: &str| {
                let at = match s.is_empty() {
                    true => 0,
                    false => s.as_ptr() as usize - diff.as_ptr() as usize,
                };
                at..at + s.len()
            };
            let all = rows(diff);
            let max = all
                .iter()
                .filter_map(|r| match *r {
                    Row::Code { old, new, .. } => old.max(new),
                    _ => None,
                })
                .max()
                .unwrap_or(0);
            *p = Rc::new(Parsed {
                diff: diff.to_string(),
                rows: all.iter().map(|r| r.map(range)).collect(),
                max,
            });
        }
        p.clone()
    })
}

/// First line number after `mark` in a hunk header.
fn start(header: &str, mark: char) -> u32 {
    header
        .split_whitespace()
        .skip(1)
        // The function context follows the closing `@@`.
        .take_while(|w| !w.starts_with("@@"))
        .filter_map(|w| w.strip_prefix(mark))
        .last()
        .and_then(|w| w.split(',').next()?.parse().ok())
        .unwrap_or(1)
}

/// How many lines of `diff` are shown (file headers are not): the scroll range.
pub(super) fn shown_lines(diff: &str) -> usize {
    rows(diff).len()
}

/// The diff without its file headers. Text that is no diff is content, numbered.
fn rows(diff: &str) -> Vec<Row<&str>> {
    let is_diff = ["diff ", "@@", "* Unmerged", "Binary files"]
        .iter()
        .any(|p| diff.starts_with(p));
    if !is_diff {
        return (1..)
            .zip(diff.lines())
            .map(|(n, text)| Row::Code {
                old: None,
                new: Some(n),
                sign: "",
                text,
            })
            .collect();
    }
    let mut out = Vec::new();
    // Columns of signs; 0 = before the first hunk.
    let mut cols = 0;
    let (mut old, mut new) = (0, 0);
    for l in diff.lines() {
        if l.starts_with("@@") {
            cols = l.chars().take_while(|&c| c == '@').count() - 1;
            (old, new) = (start(l, '-'), start(l, '+'));
            out.push(Row::Hunk(l));
        } else if l.starts_with("diff --") {
            cols = 0;
        } else if cols == 0 {
            let hidden = ["index ", "--- ", "+++ "];
            if !hidden.iter().any(|p| l.starts_with(p)) {
                out.push(Row::Info(l));
            }
        } else if l.starts_with('\\') || l.starts_with("* Unmerged") {
            out.push(Row::Info(l));
        } else {
            let at = l.char_indices().nth(cols).map_or(l.len(), |(i, _)| i);
            let (sign, text) = l.split_at(at);
            let (mut o, mut n) = (None, None);
            if !sign.contains('+') {
                o = Some(old);
                old += 1;
            }
            if !sign.contains('-') {
                n = Some(new);
                new += 1;
            }
            out.push(Row::Code {
                old: o,
                new: n,
                sign,
                text,
            });
        }
    }
    out
}

/// Tabs to the next multiple of 4, other control characters dropped.
fn push_text(out: &mut String, col: &mut usize, s: &str, max: usize) {
    for c in s.chars() {
        if *col >= max {
            break;
        }
        if c == '\t' {
            let n = 4 - *col % 4;
            out.extend(std::iter::repeat_n(' ', n));
            *col += n;
        } else if !c.is_control() {
            out.push(c);
            *col += 1;
        }
    }
}

fn code_spans(text: &str, toks: &[hl::Span], width: usize, st: &Styles) -> Vec<Span<'static>> {
    let mut col = 0;
    let mut out = Vec::new();
    let mut put = |part: &str, style: Style| {
        let mut s = String::new();
        push_text(&mut s, &mut col, part, width);
        if !s.is_empty() {
            out.push(Span::styled(s, style));
        }
    };
    let mut at = 0;
    for t in toks {
        put(&text[at..t.start], st.tok(Tok::Plain));
        put(&text[t.start..t.end], st.tok(t.tok));
        at = t.end;
    }
    put(&text[at..], st.tok(Tok::Plain));
    out
}

/// The `height` rows from `top` on, each with its background tint.
fn diff_lines(
    p: &Parsed,
    path: &str,
    top: usize,
    height: usize,
    width: usize,
    st: &Styles,
) -> Vec<(Line<'static>, Style)> {
    let rows = &p.rows;
    let at = |i: usize| rows.get(i).map(|r| r.map(|r| &p.diff[r]));
    let end = rows.len().min(top + height);
    let first = match (at(0), at(1)) {
        (
            Some(Row::Code {
                new: Some(1), text, ..
            }),
            _,
        )
        | (
            _,
            Some(Row::Code {
                new: Some(1), text, ..
            }),
        ) => text,
        _ => "",
    };
    let lang = pick_lang(Path::new(path), first, true);
    // A hunk starts from a fresh state, so nothing above it matters.
    let low = top.min(end).saturating_sub(LOOKBACK);
    let from = rows[low..top.min(end)]
        .iter()
        .rposition(|r| matches!(r, Row::Hunk(_)))
        .map_or(low, |i| low + i);
    let digits = p.max.to_string().len().max(3);
    let (mut a, mut b) = (hl::State::default(), hl::State::default());
    let mut out = Vec::new();
    for (i, row) in rows.iter().enumerate().take(end).skip(from) {
        let mut tint = Style::new();
        let line = match row.map(|r| &p.diff[r]) {
            Row::Hunk(l) => {
                (a, b) = Default::default();
                Line::styled(l.to_string(), st.muted)
            }
            Row::Info(l) => Line::styled(l.to_string(), st.muted),
            Row::Code {
                old,
                new,
                sign,
                text,
            } => {
                let lex = |state: &mut hl::State| {
                    lang.map_or_else(Vec::new, |l| hl::line_capped(l, state, text))
                };
                let removed = sign.contains('-');
                let toks = if removed {
                    lex(&mut a)
                } else {
                    // Context lines are on both sides.
                    if !sign.contains('+') {
                        lex(&mut a);
                    }
                    lex(&mut b)
                };
                let sign_style = if removed {
                    tint = st.del_bg;
                    st.danger
                } else if sign.contains('+') {
                    tint = st.add_bg;
                    st.ok
                } else {
                    st.muted
                };
                let num = |n: Option<u32>| {
                    let n = n.map_or_else(String::new, |n| n.to_string());
                    format!("{n:>digits$} ")
                };
                let mut spans = Vec::new();
                // A narrow lane keeps its cells for the text.
                if width >= 2 * digits + 14 {
                    if !sign.is_empty() {
                        spans.push(Span::styled(num(old), st.line_nr));
                    }
                    spans.push(Span::styled(num(new), st.line_nr));
                }
                spans.push(Span::styled(sign.to_string(), sign_style));
                if ["<<<<<<<", ">>>>>>>", "======="]
                    .iter()
                    .any(|m| text.starts_with(m))
                {
                    let mut s = String::new();
                    push_text(&mut s, &mut 0, text, width);
                    spans.push(Span::styled(s, st.warn));
                } else {
                    spans.extend(code_spans(text, &toks, width, st));
                }
                Line::from(spans)
            }
        };
        if i >= top {
            out.push((line, tint));
        }
    }
    out
}

/// Footer: `(keys, what they do)`.
fn hints(m: &Mode) -> &'static [(&'static str, &'static str)] {
    match m {
        Mode::Normal => &[
            ("spc", "stage"),
            ("e", "edit"),
            ("l", "log"),
            ("d/D", "discard"),
            ("c", "commit"),
            ("s", "sync"),
            ("p", "push"),
            ("f", "fetch"),
            ("?", "help"),
            ("q", "quit"),
        ],
        Mode::Confirm(_) => &[("y", "confirm"), ("", "any other key cancels")],
        Mode::Commit(_) => &[("Enter", "commit+push"), ("Esc", "cancel")],
        Mode::Conflict => &[
            ("m", "mine"),
            ("t", "remote"),
            ("e", "edit"),
            ("a", "mark resolved"),
            ("C", "continue"),
            ("A", "abort"),
            ("?", "help"),
        ],
        Mode::Log => &[("j/k PgUp PgDn g/G", "scroll"), ("Esc/q/l", "close")],
        Mode::Help => &[("", "any key closes")],
    }
}

/// The hints that fit `width` whole; `? help` and `q quit` go last.
fn fitting(all: &[(&'static str, &'static str)], width: u16) -> Vec<(&'static str, &'static str)> {
    let pinned = |k: &str| k == "?" || k == "q";
    // With the two blanks before the next one (the first has one).
    let size = |&(k, what): &(&str, &str)| {
        let key = if k.is_empty() {
            0
        } else {
            k.chars().count() + 1
        };
        key + what.len() + 2
    };
    let room = usize::from(width) + 1;
    let mut used: usize = all.iter().filter(|h| pinned(h.0)).map(size).sum();
    let mut full = false;
    all.iter()
        .copied()
        .filter(|h| {
            if pinned(h.0) {
                return true;
            }
            full |= used + size(h) > room;
            if !full {
                used += size(h);
            }
            !full
        })
        .collect()
}

const HELP: &[&str] = &[
    "j/k ↑/↓     select file / scroll diff",
    "Tab h ←/→   switch lane",
    "PgUp PgDn space g G   scroll diff",
    "space       stage / unstage file (file lane)",
    "e Enter     edit file",
    "l           log",
    "d / D       discard file / all (y confirms)",
    "c           commit staged (else all) and push",
    "f s r p     fetch, sync, refresh, push",
    "conflicts:  m mine, t remote, e edit,",
    "            a mark resolved, C continue, A abort",
    "q Esc       quit",
];

fn help_line(s: &'static str, st: &Styles) -> Line<'static> {
    match s.split_once("  ") {
        Some((k, d)) if !k.is_empty() && !k.ends_with(':') => Line::from(vec![
            Span::styled(k, st.accent),
            Span::raw("  "),
            Span::styled(d, st.muted),
        ]),
        _ => Line::styled(s, st.muted),
    }
}

fn centered(a: Rect, w: u16, h: u16) -> Rect {
    let w = w.min(a.width);
    let h = h.min(a.height);
    Rect::new(a.x + (a.width - w) / 2, a.y + (a.height - h) / 2, w, h)
}

fn dialog(f: &mut Frame, st: &Styles, title: &str, hints: &str, lines: Vec<Line<'static>>, w: u16) {
    let r = centered(f.area(), w, lines.len() as u16 + 2);
    let inner = popup(f, st, r, title, hints);
    f.render_widget(Paragraph::new(lines), inner);
}

/// The popup's frame on the plain background: lanes and log.
fn lane(st: &Styles, title: &str, focused: bool) -> Block<'static> {
    let fg = |s: Style| Style { bg: None, ..s };
    let border = if focused {
        st.accent.add_modifier(Modifier::BOLD)
    } else {
        fg(st.border)
    };
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(border)
        .title(Line::styled(format!(" {title} "), fg(st.title)))
}

pub fn draw(f: &mut Frame, app: &App, pal: &Styles) {
    let area = f.area();
    // Inside vv the editor is underneath.
    wipe(f, area, Style::new());
    let [head, body, foot, stat] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(area);
    let st = &app.status;
    let mut hd = vec![
        Span::styled(
            format!(" {} ", st.branch.as_deref().unwrap_or("(detached)")),
            pal.bold,
        ),
        Span::styled(
            st.upstream.clone().unwrap_or_else(|| "no upstream".into()),
            pal.muted,
        ),
    ];
    let counts: Vec<String> = [('↑', st.ahead), ('↓', st.behind)]
        .iter()
        .filter(|&&(_, n)| n > 0)
        .map(|(arrow, n)| format!("{arrow}{n}"))
        .collect();
    if !counts.is_empty() {
        hd.push(Span::raw(format!("  {}", counts.join(" "))));
    }
    let op = pal.warn.add_modifier(Modifier::BOLD);
    match st.op {
        Some(Op::Rebase) => hd.push(Span::styled("  REBASE", op)),
        Some(Op::Merge) => hd.push(Span::styled("  MERGE", op)),
        None => {}
    }
    f.render_widget(Paragraph::new(Line::from(hd)), head);

    let mut keys = vec![Span::raw(" ")];
    for (i, (k, what)) in fitting(hints(&app.mode), foot.width)
        .into_iter()
        .enumerate()
    {
        if i > 0 {
            keys.push(Span::raw("  "));
        }
        if !k.is_empty() {
            keys.push(Span::styled(k, pal.accent));
            keys.push(Span::raw(" "));
        }
        keys.push(Span::styled(what, pal.muted));
    }
    f.render_widget(Paragraph::new(Line::from(keys)), foot);
    f.render_widget(Paragraph::new(Span::raw(format!(" {}", app.msg))), stat);

    if app.mode == Mode::Log {
        let lines: Vec<Line> = app
            .log
            .lines()
            .skip(app.log_scroll)
            .take(body.height.saturating_sub(2) as usize)
            .map(|l| Line::from(l.to_string()))
            .collect();
        f.render_widget(Paragraph::new(lines).block(lane(pal, "Log", true)), body);
        return;
    }

    let [left, right] =
        Layout::horizontal([Constraint::Ratio(1, 3), Constraint::Ratio(2, 3)]).areas(body);
    let rows_shown = left.height.saturating_sub(2) as usize;
    let top = if app.sel >= rows_shown {
        app.sel + 1 - rows_shown
    } else {
        0
    };
    let width = left.width.saturating_sub(2) as usize;
    let items: Vec<Line> = app
        .list
        .iter()
        .enumerate()
        .skip(top)
        .take(rows_shown)
        .map(|(i, c)| {
            let selected = i == app.sel;
            let base = match (selected, app.focus == Focus::Left) {
                (false, _) => Style::new(),
                (true, true) => pal.sel,
                (true, false) => pal.sel_dim,
            };
            // On the selection a colour that would vanish takes the row's own.
            let color = |s: Style| match selected {
                false => s,
                true if s.fg.is_none() || s.fg == base.bg => base,
                true => base.patch(s),
            };
            let mark = match c.kind {
                Kind::Untracked | Kind::Conflicted => ' ',
                _ if st.partial.contains(&c.path) => '◐',
                _ if st.staged.contains(&c.path) => '●',
                _ => ' ',
            };
            let name_at = c.path.rfind('/').map_or(0, |i| i + 1);
            let (dir, name) = c.path.split_at(name_at);
            let mut spans = vec![
                if selected {
                    Span::styled("▌", base.patch(pal.bar))
                } else {
                    Span::raw(" ")
                },
                Span::styled(format!("{mark} "), base),
                Span::styled(
                    letter(&c.kind).to_string(),
                    color(letter_style(&c.kind, pal)),
                ),
                Span::styled(" ", base),
                Span::styled(dir.to_string(), if selected { base } else { pal.muted }),
                Span::styled(name.to_string(), base),
            ];
            let used: usize = spans.iter().map(Span::width).sum();
            spans.push(Span::styled(" ".repeat(width.saturating_sub(used)), base));
            Line::from(spans)
        })
        .collect();
    let title = format!("Files ({})", app.list.len());
    f.render_widget(
        Paragraph::new(items).block(lane(pal, &title, app.focus == Focus::Left)),
        left,
    );

    let path = app.selected().map(|c| c.path.as_str());
    let frame = lane(pal, path.unwrap_or("Diff"), app.focus == Focus::Right);
    let inner = frame.inner(right);
    f.render_widget(frame, right);
    if app.list.is_empty() {
        f.render_widget(
            Paragraph::new(Span::styled("  no changes", pal.muted)),
            inner,
        );
    } else {
        let all = parsed(&app.diff);
        // `scroll` counts shown lines; the app clamps it to the raw ones, never fewer.
        let top = app.scroll.min(all.rows.len().saturating_sub(1));
        let shown = diff_lines(
            &all,
            path.unwrap_or(""),
            top,
            inner.height as usize,
            inner.width as usize,
            pal,
        );
        for (y, (line, bg)) in (inner.y..).zip(shown) {
            let r = Rect::new(inner.x, y, inner.width, 1);
            f.render_widget(Paragraph::new(line), r);
            tint(f.buffer_mut(), r, bg);
        }
    }

    match &app.mode {
        Mode::Confirm(c) => {
            let q = match c {
                Confirm::One => format!(
                    "Discard {}?",
                    app.selected().map_or("file", |c| c.path.as_str())
                ),
                Confirm::All => format!("Discard ALL {} changes?", app.list.len()),
            };
            let l = vec![Line::styled(q, pal.danger)];
            dialog(f, pal, "Confirm", "y = yes, any other key = no", l, 50);
        }
        Mode::Commit(s) => {
            let l = vec![Line::from(vec![
                Span::styled("> ", pal.accent),
                Span::raw(s.clone()),
                Span::styled("█", pal.surface_muted),
            ])];
            let title = match st.staged.len() {
                0 => "Commit message".to_string(),
                n => format!("Commit staged ({n})"),
            };
            let w = area.width.saturating_sub(6).min(80);
            dialog(f, pal, &title, "Enter commit+push  Esc cancel", l, w);
        }
        Mode::Help => {
            let l = HELP.iter().map(|s| help_line(s, pal)).collect();
            dialog(f, pal, "Help", "any key closes", l, 62);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::super::repo::{Change, Status};
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::style::Color;

    fn render(app: &App) -> (ratatui::buffer::Buffer, Styles) {
        let pal = Styles::from_env();
        let mut t = Terminal::new(TestBackend::new(90, 14)).unwrap();
        t.draw(|f| draw(f, app, &pal)).unwrap();
        (t.backend().buffer().clone(), pal)
    }

    fn text(b: &ratatui::buffer::Buffer) -> String {
        let w = b.area.width as usize;
        b.content()
            .chunks(w)
            .map(|r| r.iter().map(|c| c.symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn app() -> App {
        let mut a = App::new();
        a.status = Status {
            branch: Some("main".into()),
            upstream: Some("origin/main".into()),
            ahead: 2,
            behind: 1,
            op: Some(Op::Rebase),
            ..Default::default()
        };
        a.list = vec![
            Change {
                path: "src/a.rs".into(),
                kind: Kind::Modified,
            },
            Change {
                path: "new.txt".into(),
                kind: Kind::Untracked,
            },
            Change {
                path: "bad.rs".into(),
                kind: Kind::Conflicted,
            },
        ];
        a.diff = "@@ -1 +1 @@\n-old\n+new\n".into();
        a.msg = "hello status".into();
        a
    }

    #[test]
    fn header_lanes_and_footer() {
        let (b, _) = render(&app());
        let t = text(&b);
        for s in [
            "main",
            "origin/main",
            "↑2 ↓1",
            "REBASE",
            "Files (3)",
            "M src/a.rs",
            "U new.txt",
            "! bad.rs",
            "@@ -1 +1 @@",
            "+new",
            "hello status",
            "spc stage",
            "d/D discard",
            "q quit",
        ] {
            assert!(t.contains(s), "missing {s:?} in\n{t}");
        }
    }

    #[test]
    fn staged_markers_and_commit_title() {
        let mut a = app();
        a.status.staged = vec!["src/a.rs".into(), "bad.rs".into(), "new.txt".into()];
        a.status.partial = vec!["bad.rs".into()];
        let t = text(&render(&a).0);
        assert!(t.contains("● M src/a.rs"), "{t}");
        assert!(!t.contains("● U") && !t.contains("◐ !"), "{t}");
        a.list[1].kind = Kind::Modified;
        a.status.partial = vec!["new.txt".into()];
        assert!(text(&render(&a).0).contains("◐ M new.txt"));
        a.mode = Mode::Commit(String::new());
        assert!(text(&render(&a).0).contains("Commit staged (3)"));
        a.status.staged.clear();
        assert!(text(&render(&a).0).contains("Commit message"));
    }

    #[test]
    fn log_view() {
        let mut a = app();
        a.mode = Mode::Log;
        a.log = "aaa first\nbbb second\n".into();
        a.log_scroll = 1;
        let t = text(&render(&a).0);
        assert!(t.contains(" Log ") && t.contains("bbb second"), "{t}");
        assert!(
            !t.contains("aaa first") && t.contains("Esc/q/l close"),
            "{t}"
        );
    }

    #[test]
    fn diff_colors() {
        let (b, pal) = render(&app());
        let w = b.area.width as usize;
        let row = b
            .content()
            .chunks(w)
            .position(|r| {
                r.iter()
                    .map(|c| c.symbol())
                    .collect::<String>()
                    .contains("+new")
            })
            .unwrap();
        let x = b.content()[row * w..(row + 1) * w]
            .iter()
            .position(|c| c.symbol() == "+")
            .unwrap();
        assert_eq!(
            b[(x as u16, row as u16)].fg,
            pal.ok.fg.unwrap_or(Color::Reset)
        );
    }

    #[test]
    fn overlays() {
        let mut a = app();
        a.mode = Mode::Confirm(Confirm::All);
        assert!(text(&render(&a).0).contains("Discard ALL 3 changes?"));
        a.mode = Mode::Confirm(Confirm::One);
        assert!(text(&render(&a).0).contains("Discard src/a.rs?"));
        a.mode = Mode::Commit("fix it".into());
        assert!(text(&render(&a).0).contains("> fix it"));
        a.mode = Mode::Help;
        assert!(text(&render(&a).0).contains("quit"));
        a.mode = Mode::Conflict;
        assert!(text(&render(&a).0).contains("m mine"));
    }

    fn row_of(b: &ratatui::buffer::Buffer, needle: &str) -> u16 {
        text(b)
            .lines()
            .position(|l| l.contains(needle))
            .unwrap_or_else(|| panic!("no {needle:?} in\n{}", text(b))) as u16
    }

    const GIT: &str = "diff --git a/src/a.rs b/src/a.rs\nindex 111..222 100644\n\
        --- a/src/a.rs\n+++ b/src/a.rs\n@@ -7,2 +7,2 @@\n let a = 1;\n-let b = 2;\n+let b = 3;\n";

    #[test]
    fn diff_headers_hidden_with_line_numbers() {
        let mut a = app();
        a.diff = GIT.into();
        let (b, _) = render(&a);
        let t = text(&b);
        for s in ["diff --git", "index 111", "--- a/", "+++ b/"] {
            assert!(!t.contains(s), "{s:?} shown in\n{t}");
        }
        for s in [
            "@@ -7,2 +7,2 @@",
            "  7   7  let a",
            "  8     -let b = 2;",
            "      8 +let b = 3;",
        ] {
            assert!(t.contains(s), "missing {s:?} in\n{t}");
        }
        a.diff = "diff --git a/n b/n\nnew file mode 100644\nindex 0..0\n".into();
        assert!(text(&render(&a).0).contains("new file mode"));
    }

    #[test]
    fn content_without_hunks_is_shown_whole() {
        let mut a = app();
        a.diff = "--- front matter\nindex me\n".into();
        let t = text(&render(&a).0);
        assert!(
            t.contains("--- front matter") && t.contains("index me"),
            "{t}"
        );
    }

    #[test]
    fn scrolling_counts_shown_lines_and_reaches_the_end() {
        let mut a = app();
        a.diff = GIT.into();
        a.scroll = 1;
        let t = text(&render(&a).0);
        assert!(!t.contains("@@") && t.contains("let a"), "{t}");
        a.scroll = GIT.lines().count() - 1;
        assert!(text(&render(&a).0).contains("+let b = 3;"));
    }

    #[test]
    fn tint_spans_the_lane_and_syntax_is_coloured() {
        let mut a = app();
        a.diff = GIT.into();
        let (b, pal) = render(&a);
        for (needle, bg, sign) in [
            ("+let b", pal.add_bg, pal.ok),
            ("-let b", pal.del_bg, pal.danger),
        ] {
            let y = row_of(&b, needle);
            let bg = bg.bg.unwrap_or(Color::Reset);
            assert_eq!(b[(b.area.width - 2, y)].bg, bg, "{needle}");
            let line: Vec<&str> = (0..b.area.width).map(|x| b[(x, y)].symbol()).collect();
            let x = (31..b.area.width)
                .find(|&x| line[x as usize] == &needle[..1])
                .unwrap();
            assert_eq!(b[(x, y)].fg, sign.fg.unwrap_or(Color::Reset));
            let kw = pal.tok(crate::hl::Tok::Keyword).fg.unwrap_or(Color::Reset);
            assert_eq!(b[(x + 1, y)].fg, kw, "{needle}");
        }
    }

    #[test]
    fn selected_row_has_the_bar_and_frames_are_rounded() {
        let mut a = app();
        let (b, pal) = render(&a);
        let y = row_of(&b, "M src/a.rs");
        assert_eq!(b[(1, y)].symbol(), "▌");
        assert_eq!(b[(28, y)].bg, pal.sel.bg.unwrap_or(Color::Reset));
        assert_eq!(b[(0, 1)].symbol(), "╭");
        a.focus = Focus::Right;
        let (b, pal) = render(&a);
        assert_eq!(b[(28, y)].bg, pal.sel_dim.bg.unwrap_or(Color::Reset));
    }

    #[test]
    fn zero_counts_are_hidden() {
        let mut a = app();
        a.status.ahead = 0;
        let t = text(&render(&a).0);
        assert!(!t.contains('↑') && t.contains("↓1"), "{t}");
        a.status.behind = 0;
        assert!(!text(&render(&a).0).contains('↓'));
    }

    #[test]
    fn empty_list() {
        let (b, _) = render(&App::new());
        assert!(text(&b).contains("no changes"));
    }

    #[test]
    fn hunk_starts_ignore_the_function_context() {
        let h = "@@ -120,7 +130,7 @@ fn a() -> u32 +x";
        assert_eq!((start(h, '-'), start(h, '+')), (120, 130));
        let h = "@@@ -1,2 -3,4 +5,6 @@@ b() -> u8";
        assert_eq!((start(h, '-'), start(h, '+')), (3, 5));
    }

    #[test]
    fn a_diff_is_parsed_once_not_per_frame() {
        let mut a = app();
        a.diff = "@@ -1 +1 @@\n-parsed\n+once\n".into();
        let before = PARSES.get();
        render(&a);
        render(&a);
        assert_eq!(PARSES.get(), before + 1);
        a.diff = "@@ -1 +1 @@\n-parsed\n+again\n".into();
        assert!(text(&render(&a).0).contains("+again"));
        assert_eq!(PARSES.get(), before + 2);
    }

    #[test]
    fn long_lines_are_not_highlighted_and_plain_text_has_a_fg() {
        let mut a = app();
        let long = "a".repeat(3000);
        a.diff = format!("@@ -1 +1,2 @@\n+let x // {long}\n+let two\n");
        let (b, pal) = render(&a);
        let kw = pal.tok(crate::hl::Tok::Keyword).fg.unwrap_or(Color::Reset);
        let at = |needle: &str| {
            let y = row_of(&b, needle);
            let l: String = (0..b.area.width).map(|x| b[(x, y)].symbol()).collect();
            let x = l[..l.find(needle).unwrap()].chars().count() as u16;
            b[(x, y)].clone()
        };
        assert_eq!(at("let two").fg, kw);
        assert_ne!(at("let x").fg, kw);
        if pal.add_bg.bg.is_some() {
            assert_ne!(at("two").fg, Color::Reset);
        }
    }

    #[test]
    fn narrow_footer_drops_whole_hints() {
        let a = app();
        let pal = Styles::from_env();
        let mut t = Terminal::new(TestBackend::new(70, 14)).unwrap();
        t.draw(|f| draw(f, &a, &pal)).unwrap();
        let s = text(t.backend().buffer());
        let foot = s.lines().nth(12).unwrap().trim();
        assert!(foot.ends_with("? help  q quit"), "{foot}");
        for hint in foot.split("  ") {
            assert!(
                hints(&Mode::Normal)
                    .iter()
                    .any(|(k, w)| hint == format!("{k} {w}")),
                "{hint:?} in {foot}"
            );
        }
    }
}
