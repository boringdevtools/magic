//! Draws the window of a search.

use super::app::{App, Row};
use super::results::{Stage, host};
use crate::tui::Palette;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

const KEYS: &str = "enter open · k keep · x drop · / search again · a answer again · d dig deeper · g Google · space scroll · q close";

fn width(s: &str) -> usize {
    Span::raw(s).width()
}

/// At most so wide, with `…` at the end if something is missing.
fn cut(s: &str, most: usize) -> String {
    if width(s) <= most {
        return s.to_owned();
    }
    let mut out = String::new();
    for c in s.chars() {
        if width(&out) + 2 > most {
            break;
        }
        out.push(c);
    }
    out.push('…');
    out
}

/// Lines of at most `most`; later ones start below the text of a list item.
fn wrap(text: &str, most: usize) -> Vec<String> {
    let mut out = Vec::new();
    for l in text.lines() {
        let l = l.trim_end().replace("**", "");
        let blank = l.len() - l.trim_start().len();
        let item = l.trim_start().starts_with("- ") || l.trim_start().starts_with("* ");
        let indent = " ".repeat((blank + if item { 2 } else { 0 }).min(most / 2));
        let mut line = " ".repeat(blank.min(most / 2));
        let mut empty = true;
        for w in l.split_whitespace() {
            if !empty && width(&line) + 1 + width(w) > most {
                out.push(std::mem::replace(&mut line, indent.clone()));
                empty = true;
            }
            if !empty {
                line.push(' ');
            }
            line.push_str(w);
            empty = false;
        }
        out.push(line);
    }
    out
}

/// The numbers of the sources stand out.
fn numbers(line: &str, pal: &Palette) -> Line<'static> {
    let mut spans = Vec::new();
    let mut rest = line;
    while let Some(at) = rest.find('[') {
        let end = rest[at..].find(']').map(|e| at + e + 1);
        let Some(end) = end else { break };
        let inner = &rest[at + 1..end - 1];
        let number = !inner.is_empty()
            && inner
                .chars()
                .all(|c| c.is_ascii_digit() || ", ".contains(c));
        spans.push(Span::raw(rest[..at].to_owned()));
        let style = if number { pal.ok } else { Style::new() };
        spans.push(Span::styled(rest[at..end].to_owned(), style));
        rest = &rest[end..];
    }
    spans.push(Span::raw(rest.to_owned()));
    Line::from(spans)
}

fn answer(app: &App, wide: usize, pal: &Palette) -> Vec<Line<'static>> {
    let head = |t: &str| Line::from(Span::styled(t.to_owned(), pal.muted));
    let mut out = vec![head("ANSWER")];
    if app.note.answer.is_empty() {
        let text = match app.results.stage {
            _ if app.results.runs.is_empty() => {
                "No answer yet. Press / to search, a to ask Claude."
            }
            Stage::Searching => "Searching …",
            Stage::Reading => "Reading the best pages …",
            Stage::Ready => "Claude reads the pages and writes the answer here.",
        };
        out.push(Line::from(text));
    }
    out.extend(wrap(&app.note.answer, wide).iter().map(|l| numbers(l, pal)));
    if !app.note.unsure.is_empty() {
        out.push(Line::default());
        out.push(head("UNSURE"));
        out.extend(wrap(&app.note.unsure, wide).iter().map(|l| numbers(l, pal)));
    }
    out
}

/// The list, and in which lines the selected row is.
fn list(app: &App, wide: usize, pal: &Palette) -> (Vec<Line<'static>>, (usize, usize)) {
    let mut out = Vec::new();
    let mut at = (0, 0);
    let mut section = "";
    for (i, row) in app.rows().iter().enumerate() {
        let (name, mark, title, url, by, more) = match row {
            Row::Source(s) => {
                let s = &app.note.sources[*s];
                let mark = if s.kept {
                    "★"
                } else if app.report.proven.contains(&s.n) {
                    "✓"
                } else if s.quote.is_empty() {
                    " "
                } else {
                    "?"
                };
                let title = format!("{:>2} {}", s.n, s.title);
                ("SOURCES", mark, title, &s.url, s.by.clone(), &s.quote)
            }
            Row::Found(f) => {
                let f = &app.results.found[*f];
                let title = format!("   {}", f.title);
                ("ALSO FOUND", " ", title, &f.url, f.by.join(", "), &f.text)
            }
        };
        if name != section {
            if !section.is_empty() {
                out.push(Line::default());
            }
            out.push(Line::from(Span::styled(name, pal.muted)));
            section = name;
        }
        let from = out.len();
        let end = format!("{} · {by}", host(url));
        let end = cut(&end, wide / 2);
        let room = wide.saturating_sub(width(&end) + 4);
        let title = cut(&title, room);
        let fill = " ".repeat(room.saturating_sub(width(&title)) + 2);
        if i == app.sel {
            let all = format!("{mark} {title}{fill}{end}");
            out.push(Line::from(Span::styled(all, pal.sel)));
            let below = wrap(&super::note::line(more), wide.saturating_sub(5));
            for l in below.iter().take(3) {
                out.push(Line::from(Span::styled(format!("     {l}"), pal.muted)));
            }
            at = (from, out.len());
        } else {
            out.push(Line::from(vec![
                Span::styled(format!("{mark} "), pal.ok),
                Span::raw(title),
                Span::styled(format!("{fill}{end}"), pal.muted),
            ]));
        }
    }
    (out, at)
}

pub fn draw(f: &mut Frame<'_>, app: &mut App, pal: &Palette) {
    let area = f.area();
    if area.width < 12 || area.height < 6 {
        return;
    }
    let wide = (area.width - 4) as usize;
    let part = |y: u16, h: u16| Rect::new(area.x + 2, area.y + y, area.width - 4, h);
    let question = cut(&app.note.question, wide);
    f.render_widget(Paragraph::new(Span::styled(question, pal.bold)), part(0, 1));
    let runs = app.results.runs_line();
    let mut state = if runs.is_empty() {
        format!("{} · {}", app.note.date, app.note.status)
    } else {
        runs
    };
    // First, so that no long line of engines cuts it off.
    if !app.note.account.is_empty() {
        state = format!("Claude: {} · {state}", app.note.account);
    }
    let state = cut(&state, wide);
    f.render_widget(Paragraph::new(Span::styled(state, pal.muted)), part(1, 1));

    let body = area.height - 5;
    let text = answer(app, wide, pal);
    let (rows, at) = list(app, wide, pal);
    // The answer gets what it needs, the list at least a third.
    let least = (rows.len() as u16).min(body / 3 + 1);
    let top = (text.len() as u16).min(body - least);
    app.scroll = app
        .scroll
        .min(text.len() as u16 - top.min(text.len() as u16));
    f.render_widget(Paragraph::new(text).scroll((app.scroll, 0)), part(3, top));
    let height = (body - top).saturating_sub(1) as usize;
    let from = at.1.saturating_sub(height).min(at.0);
    let shown: Vec<Line<'_>> = rows.into_iter().skip(from).take(height).collect();
    f.render_widget(Paragraph::new(shown), part(4 + top, height as u16));

    let last = part(area.height - 1, 1);
    if let Some(t) = &app.input {
        let line = format!("/ {t}");
        let skip = (width(&line) + 1).saturating_sub(wide) as u16;
        f.render_widget(Paragraph::new(line.as_str()).scroll((0, skip)), last);
        f.set_cursor_position((last.x + (width(&line) as u16).min(last.width - 1), last.y));
    } else if app.msg.is_empty() {
        let keys = Span::styled(cut(KEYS, wide), pal.muted);
        f.render_widget(Paragraph::new(keys), last);
    } else {
        f.render_widget(Paragraph::new(cut(&app.msg, wide)), last);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::search::note::Report;
    use crate::cmd::search::results::{Hit, Results, Run};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn show(app: &mut App, w: u16, h: u16) -> String {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        let pal = Palette::from_theme(&cascivo_tui::Theme::default());
        t.draw(|f| draw(f, app, &pal)).unwrap();
        let b = t.backend().buffer().clone();
        (0..h)
            .map(|y| {
                let l: String = (0..w).map(|x| b[(x, y)].symbol()).collect();
                l.trim_end().to_owned() + "\n"
            })
            .collect()
    }

    fn app(answer: &str) -> App {
        let text = format!(
            "---\nquestion: Is it so?\ndate: 2026-12-29\nstatus: open\n---\n\n## Answer\n\n{answer}\n\n## Sources\n\n1. [First](https://www.a.com/x) · exa\n   > a sentence\n2. [Mine](https://k.com) · exa ★\n"
        );
        let mut r = Results {
            runs: vec![Run {
                engine: "exa".into(),
                count: Some(2),
                ..Run::default()
            }],
            ..Results::default()
        };
        let all: Vec<Hit> = (0..30)
            .map(|n| Hit {
                title: format!("Page {n}"),
                url: format!("https://p{n}.com"),
                text: "what it says".into(),
            })
            .collect();
        r.merge("exa", &all);
        let mut a = App::default();
        let report = Report {
            proven: vec![1],
            ..Report::default()
        };
        a.take(text, r, report);
        a
    }

    #[test]
    fn everything_has_its_place() {
        let mut a = app("Yes, it **is** [1].");
        let s = show(&mut a, 70, 20);
        for part in [
            "Is it so?",
            "exa 2",
            "Yes, it is [1].",
            "✓  1 First",
            "a.com · exa",
            "a sentence",
            "★  2 Mine",
            "ALSO FOUND",
            "Page 0",
            "enter open",
        ] {
            assert!(s.contains(part), "{part}\n{s}");
        }
        a.sel = 31;
        let s = show(&mut a, 70, 20);
        assert!(s.contains("Page 29") && s.contains("Yes, it is"), "{s}");
        a.input = Some("more words".into());
        assert!(show(&mut a, 70, 20).contains("/ more words"));
    }

    #[test]
    fn a_long_answer_leaves_room_and_scrolls() {
        let long: String = (0..60).map(|n| format!("- point {n} [1]\n")).collect();
        let mut a = app(&long);
        let s = show(&mut a, 60, 24);
        assert!(s.contains("point 0") && s.contains("First"), "{s}");
        a.scroll = 9999;
        let s = show(&mut a, 60, 24);
        assert!(s.contains("point 59"), "{s}");
        for (w, h) in [(1, 1), (12, 6), (13, 7), (200, 8)] {
            show(&mut a, w, h);
        }
        show(&mut App::default(), 40, 10);
    }

    #[test]
    fn lines_end_between_words() {
        assert_eq!(wrap("- one two three", 9), ["- one two", "  three"]);
        assert_eq!(wrap("a\n\nb", 9), ["a", "", "b"]);
        assert_eq!(cut("abcdef", 4), "abc…");
    }
}
