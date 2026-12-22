//! Key table, which-key popup (Space), full help (`?` / `Space ?` / F1) and the start screen.

use super::{App, Overlay};
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};

/// `(section, keys, description)`; keys starting with `Space ` form the which-key popup.
type Key = (&'static str, &'static str, &'static str);

const KEYS: &[Key] = &[
    ("General", "F1", "help (also ? in tree, Space ?)"),
    ("General", "Ctrl-s", "save"),
    ("General", "Ctrl-q", "quit (twice if unsaved)"),
    ("General", "Tab", "switch tree / editor"),
    ("General", "Ctrl-h / Ctrl-l", "focus tree / editor"),
    ("General", "?", "help (tree)"),
    ("Leader", "Space e", "toggle tree"),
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
    ("Pickers", "Up / Down, Ctrl-p / Ctrl-n", "select"),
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
    ("Motion", "zz zt zb", "scroll line to middle, top, bottom"),
    ("Motion", "* / #", "search word forward / back"),
    ("Motion", "/  n / N", "search, next / previous"),
    ("Edit", "i a I A o O", "insert"),
    ("Edit", "d c y > <", "operator + motion"),
    ("Edit", "dd cc yy >> <<", "operator on lines"),
    ("Edit", "iw aw iW ip ap it at", "objects: word, para, tag"),
    ("Edit", "i\" a\" i' a' i` a`", "objects: quotes"),
    ("Edit", "i( a[ i{ a< ib aB", "objects: brackets"),
    ("Edit", "D C Y", "to end of line, yank line"),
    (
        "Edit",
        "x X J ~ r s S",
        "delete, join, case, replace, subst",
    ),
    ("Edit", "p / P", "paste after / before"),
    ("Edit", "\"+ / \"*", "use the clipboard (\"+p)"),
    ("Edit", "u / Ctrl-r", "undo / redo"),
    ("Edit", ".", "repeat change"),
    ("Edit", "gcc", "toggle comment"),
    ("Visual", "v / V", "characters / lines"),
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
    ("Commands", ":set rnu|nornu|wrap|nowrap", "options"),
    ("Commands", ":!cmd", "run command"),
];

const START_KEYS: &[&str] = &["Space f", "Space /", "Space e", "Space r", "F1", "Ctrl-q"];

const KEYS_W: usize = 28;
const CHORD_W: usize = 20;

/// Full-help state.
#[derive(Debug, Clone, Default)]
pub struct Help {
    scroll: usize,
    /// Rows shown by the last draw.
    page: usize,
}

/// Section headers and key rows as `(is_header, text)`.
fn rows() -> Vec<(bool, String)> {
    let mut out = Vec::new();
    let mut last = "";
    for &(section, keys, desc) in KEYS {
        if section != last {
            out.push((true, section.to_string()));
            last = section;
        }
        out.push((false, format!("  {keys:<KEYS_W$}{desc}")));
    }
    out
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
        let max = rows().len().saturating_sub(h.page.max(1));
        let page = h.page.max(1);
        h.scroll = match k.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.overlay = None;
                return;
            }
            KeyCode::Char('j') | KeyCode::Down => h.scroll + 1,
            KeyCode::Char('k') | KeyCode::Up => h.scroll.saturating_sub(1),
            KeyCode::PageDown => h.scroll + page,
            KeyCode::PageUp => h.scroll.saturating_sub(page),
            _ => h.scroll,
        }
        .min(max);
    }

    /// Which-key popup or full help over `body` (everything above the status line).
    pub(super) fn draw_help(&mut self, f: &mut Frame, body: Rect) {
        let st = self.styles;
        if let Some(Overlay::Help(h)) = &mut self.overlay {
            let all = rows();
            h.page = (body.height as usize).saturating_sub(1);
            h.scroll = h.scroll.min(all.len().saturating_sub(h.page.max(1)));
            let mut lines = vec![Line::from(Span::styled(
                " Keys  (j/k PgUp/PgDn scroll, Esc/q close)",
                st.status,
            ))];
            lines.extend(
                all.into_iter()
                    .skip(h.scroll)
                    .take(h.page)
                    .map(|(head, t)| {
                        Line::from(Span::styled(t, if head { st.bold } else { st.fg }))
                    }),
            );
            f.render_widget(Clear, body);
            f.render_widget(Paragraph::new(lines), body);
        } else if self.leader && self.overlay.is_none() {
            let chords: Vec<(&str, &str)> = KEYS
                .iter()
                .filter_map(|&(_, k, d)| Some((k.strip_prefix("Space ")?, d)))
                .collect();
            let cols = (body.width as usize / CHORD_W).clamp(1, chords.len());
            let per_col = chords.len().div_ceil(cols);
            let mut lines = vec![Line::from(Span::styled(" Space", st.status))];
            lines.extend((0..per_col).map(|row| {
                let mut spans = Vec::new();
                for (key, desc) in chords.iter().skip(row).step_by(per_col) {
                    spans.push(Span::styled(format!(" {key} "), st.bold));
                    spans.push(Span::styled(format!("{desc:<w$}", w = CHORD_W - 3), st.fg));
                }
                Line::from(spans)
            }));
            let h = (lines.len() as u16).min(body.height);
            let r = Rect::new(body.x, body.bottom() - h, body.width, h);
            f.render_widget(Clear, r);
            f.render_widget(Paragraph::new(lines), r);
        }
    }

    /// Shown in the editor area while no buffer is open.
    pub(super) fn draw_start(&self, f: &mut Frame, r: Rect) {
        let st = self.styles;
        let mut lines = vec![
            Line::default(),
            Line::from(Span::styled(r"  \ /\ /", st.bold)),
            Line::from(Span::styled(r"   \_/\_/  vv", st.bold)),
            Line::default(),
        ];
        for want in START_KEYS {
            if let Some((_, k, d)) = KEYS.iter().find(|(_, k, _)| k == want) {
                let d = if *k == "F1" { "help" } else { d };
                lines.push(Line::from(vec![
                    Span::styled(format!("  {k:<10}"), st.bold),
                    Span::styled(d, st.muted),
                ]));
            }
        }
        if !self.recent.is_empty() {
            lines.push(Line::default());
            lines.push(Line::from(Span::styled("  recent", st.bold)));
            let recent = self.recent.iter().take(r.height as usize).enumerate();
            lines.extend(recent.map(|(i, p)| {
                let p = p.strip_prefix(&self.root).unwrap_or(p);
                // Keys 1-9 open these.
                let n = if i < 9 {
                    (i + 1).to_string()
                } else {
                    " ".into()
                };
                Line::from(Span::styled(format!("  {n} {}", p.display()), st.fg))
            }));
        }
        f.render_widget(Paragraph::new(lines), r);
    }
}
