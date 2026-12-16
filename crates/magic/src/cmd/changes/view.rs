//! Rendering of the changes TUI: pure `App` -> ratatui frame.

use super::app::{App, Confirm, Focus, Mode};
use super::repo::{Kind, Op};
use crate::tui::Palette;
use cascivo_tui::{Role, Theme, theme::ColorDepth};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};

/// Theme colours the shared `Palette` does not carry.
struct Hues {
    accent: Style,
    danger: Style,
    warn: Style,
}

fn hues() -> Hues {
    let t = std::env::var("CASCIVO_THEME")
        .ok()
        .and_then(|n| Theme::by_name(&n).cloned())
        .unwrap_or_default()
        .quantize(ColorDepth::from_env());
    let fg = |r: Role| -> Style { Style::new().fg(t.color(r)) };
    Hues {
        accent: fg(Role::Accent),
        danger: fg(Role::Danger),
        warn: fg(Role::Warning),
    }
}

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

fn diff_style(l: &str, pal: &Palette, h: &Hues) -> Style {
    if l.starts_with("<<<<<<<") || l.starts_with(">>>>>>>") || l.starts_with("=======") {
        h.warn
    } else if l.starts_with("@@") {
        h.accent
    } else if l.starts_with("+++") || l.starts_with("---") || l.starts_with("diff ") {
        pal.bold
    } else if l.starts_with('+') {
        pal.ok
    } else if l.starts_with('-') {
        h.danger
    } else {
        Style::new()
    }
}

fn hints(m: &Mode) -> &'static str {
    match m {
        Mode::Normal => {
            "d discard  D all  c commit+push  s sync  p push  f fetch  r refresh  ? help  q quit"
        }
        Mode::Confirm(_) => "y confirm  any other key cancels",
        Mode::Commit(_) => "Enter commit+push  Esc cancel",
        Mode::Conflict => "m mine  t remote  e edit  a mark resolved  C continue  A abort  ? help",
        Mode::Help => "any key closes",
    }
}

const HELP: &[&str] = &[
    "j/k ↑/↓     select file / scroll diff",
    "Tab h/l ←/→ switch lane",
    "PgUp PgDn space g G   scroll diff",
    "d / D       discard file / all (y confirms)",
    "c           commit all and push",
    "f s r p     fetch, sync, refresh, push",
    "conflicts:  m mine, t remote, e edit,",
    "            a mark resolved, C continue, A abort",
    "q Esc       quit",
];

fn centered(a: Rect, w: u16, h: u16) -> Rect {
    let w = w.min(a.width);
    let h = h.min(a.height);
    Rect::new(a.x + (a.width - w) / 2, a.y + (a.height - h) / 2, w, h)
}

fn popup(f: &mut Frame, title: &str, lines: Vec<Line<'static>>, w: u16, pal: &Palette) {
    let r = centered(f.area(), w, lines.len() as u16 + 2);
    f.render_widget(Clear, r);
    let b = Block::default()
        .borders(Borders::ALL)
        .title(format!(" {title} "))
        .border_style(pal.bold);
    f.render_widget(Paragraph::new(lines).block(b), r);
}

pub fn draw(f: &mut Frame, app: &App, pal: &Palette) {
    let h = hues();
    let area = f.area();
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
        Span::raw(format!("  ↑{} ↓{}", st.ahead, st.behind)),
    ];
    match st.op {
        Some(Op::Rebase) => hd.push(Span::styled(
            "  REBASE",
            h.warn.add_modifier(Modifier::BOLD),
        )),
        Some(Op::Merge) => hd.push(Span::styled("  MERGE", h.warn.add_modifier(Modifier::BOLD))),
        None => {}
    }
    f.render_widget(Paragraph::new(Line::from(hd)), head);

    let [left, right] =
        Layout::horizontal([Constraint::Ratio(1, 3), Constraint::Ratio(2, 3)]).areas(body);
    let lane = |t: String, on: bool| {
        let b = Block::default().borders(Borders::ALL).title(t);
        if on {
            b.border_style(h.accent.add_modifier(Modifier::BOLD))
        } else {
            b.border_style(pal.muted)
        }
    };
    let rows = left.height.saturating_sub(2) as usize;
    let top = if app.sel >= rows {
        app.sel + 1 - rows
    } else {
        0
    };
    let items: Vec<Line> = app
        .list
        .iter()
        .enumerate()
        .skip(top)
        .take(rows)
        .map(|(i, c)| {
            let style = if i == app.sel {
                pal.sel
            } else if c.kind == Kind::Conflicted {
                h.warn
            } else {
                Style::new()
            };
            Line::from(Span::styled(
                format!(" {} {}", letter(&c.kind), c.path),
                style,
            ))
        })
        .collect();
    let title = format!(" Files ({}) ", app.list.len());
    f.render_widget(
        Paragraph::new(items).block(lane(title, app.focus == Focus::Left)),
        left,
    );

    let dtitle = app
        .selected()
        .map_or(" Diff ".to_string(), |c| format!(" {} ", c.path));
    let lines: Vec<Line> = if app.list.is_empty() {
        vec![Line::from(Span::styled("  no changes", pal.muted))]
    } else {
        app.diff
            .lines()
            .skip(app.scroll)
            .take(right.height.saturating_sub(2) as usize)
            .map(|l| Line::from(Span::styled(l.to_string(), diff_style(l, pal, &h))))
            .collect()
    };
    f.render_widget(
        Paragraph::new(lines).block(lane(dtitle, app.focus == Focus::Right)),
        right,
    );

    f.render_widget(
        Paragraph::new(Span::styled(format!(" {}", hints(&app.mode)), pal.muted)),
        foot,
    );
    f.render_widget(Paragraph::new(Span::raw(format!(" {}", app.msg))), stat);

    match &app.mode {
        Mode::Confirm(c) => {
            let q = match c {
                Confirm::One => format!(
                    "Discard {}?",
                    app.selected().map_or("file", |c| c.path.as_str())
                ),
                Confirm::All => format!("Discard ALL {} changes?", app.list.len()),
            };
            let l = vec![
                Line::from(Span::styled(q, h.danger)),
                Line::from(Span::styled("y = yes, any other key = no", pal.muted)),
            ];
            popup(f, "Confirm", l, 50, pal);
        }
        Mode::Commit(s) => {
            let l = vec![Line::from(vec![
                Span::raw(format!("> {s}")),
                Span::styled("█", pal.muted),
            ])];
            popup(
                f,
                "Commit message",
                l,
                area.width.saturating_sub(6).min(80),
                pal,
            );
        }
        Mode::Help => {
            let l = HELP.iter().map(|s| Line::from(s.to_string())).collect();
            popup(f, "Help", l, 60, pal);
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

    fn render(app: &App) -> (ratatui::buffer::Buffer, Palette) {
        let pal = Palette::from_env();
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
            "d discard",
        ] {
            assert!(t.contains(s), "missing {s:?} in\n{t}");
        }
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

    #[test]
    fn empty_list() {
        let (b, _) = render(&App::new());
        assert!(text(&b).contains("no changes"));
    }
}
