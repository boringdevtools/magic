//! Drawing: tree, editor (gutter + highlight + cursor), status line, bottom bar.

use super::git;
use super::vim::Mode;
use super::{App, Focus, Overlay};
use crate::hl::Tok;
use palette_edit::pos::next_boundary;
use palette_edit::wrap::{grapheme_cells, str_cells};
use palette_edit::{Options, Pos, SpanKind};
use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::Modifier;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use std::path::Path;

const TREE_W: u16 = 30;

pub(super) struct Tab {
    /// Cells from the left edge of the tab line.
    pub x: u16,
    pub width: u16,
    pub buf: usize,
    label: String,
}

impl App {
    pub fn draw(&mut self, f: &mut Frame) {
        let a = f.area();
        if a.height < 3 || a.width < 4 {
            return;
        }
        if self.panel_shown() {
            return self.draw_panel(f);
        }
        let body_h = a.height - 2;
        let tree_w = if self.tree_visible {
            TREE_W.min(a.width / 2)
        } else {
            0
        };
        self.hit = Default::default();
        let out_h = self.output_height(body_h);
        let top_h = body_h - out_h;
        if tree_w > 0 {
            self.hit.tree = Rect::new(a.x, a.y, tree_w - 1, top_h);
            self.draw_tree(f, Rect::new(a.x, a.y, tree_w, top_h));
        }
        let mut ed = Rect::new(a.x + tree_w, a.y, a.width - tree_w, top_h);
        if self.bufs.len() > 1 && ed.height > 1 {
            self.hit.tabs = Rect::new(ed.x, ed.y, ed.width, 1);
            self.draw_tabs(f, self.hit.tabs);
            ed.y += 1;
            ed.height -= 1;
        }
        self.draw_editor(f, ed);
        self.draw_output(f, Rect::new(a.x, a.y + top_h, a.width, out_h));
        f.render_widget(
            Paragraph::new(self.status_line(a.width)),
            Rect::new(a.x, a.y + body_h, a.width, 1),
        );
        let bar = Rect::new(a.x, a.y + body_h + 1, a.width, 1);
        f.render_widget(Clear, bar);
        let (text, cursor) = match &self.overlay {
            Some(Overlay::Prompt(p)) => {
                let t = format!("{}{}", p.label, p.text);
                let c = t.chars().count() as u16;
                (t, Some(c))
            }
            Some(Overlay::Picker(_) | Overlay::Peek(_) | Overlay::Help(_)) => (String::new(), None),
            Some(Overlay::Replace(r)) => r.bar(),
            None if self.vim.bar.is_some() => {
                let b = self
                    .vim
                    .bar
                    .as_ref()
                    .map(|b| format!("{}{}", b.kind, b.text));
                let t = b.unwrap_or_default();
                let c = t.chars().count() as u16;
                (t, Some(c))
            }
            None if self.leader => ("Space-".into(), None),
            None => (self.git.blame.clone(), None),
        };
        f.render_widget(Paragraph::new(Span::styled(text, self.styles.fg)), bar);
        if let Some(c) = cursor {
            f.set_cursor_position(Position::new(bar.x + c.min(bar.width - 1), bar.y));
        }
        self.draw_picker(f);
        self.draw_peek(f);
        self.draw_replace(f, Rect::new(a.x, a.y, a.width, body_h));
        self.draw_help(f, Rect::new(a.x, a.y, a.width, body_h));
    }

    /// Buffer tabs that fit in `width`, always including the current one.
    pub(super) fn tabs(&self, width: u16) -> Vec<Tab> {
        let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned());
        let labels: Vec<String> = self
            .bufs
            .iter()
            .map(|b| {
                let n = name(&b.path);
                let twice = self.bufs.iter().filter(|o| name(&o.path) == n).count() > 1;
                let parent = b.path.parent().and_then(name).filter(|_| twice);
                let dir = parent.map_or_else(String::new, |p| p + "/");
                let dirty = if b.dirty() { " +" } else { "" };
                format!(" {dir}{}{dirty} ", n.unwrap_or_default())
            })
            .collect();
        let w: Vec<usize> = labels
            .iter()
            .map(|l| Span::raw(l.as_str()).width())
            .collect();
        let cur = self.cur.min(w.len().saturating_sub(1));
        let mut first = 0;
        while first < cur && w[first..=cur].iter().sum::<usize>() > width as usize {
            first += 1;
        }
        let mut x = 0;
        let mut out = Vec::new();
        for (buf, label) in labels.into_iter().enumerate().skip(first) {
            if x >= width {
                break;
            }
            let tw = (w[buf] as u16).min(width - x);
            out.push(Tab {
                x,
                width: tw,
                buf,
                label,
            });
            x += tw;
        }
        out
    }

    fn draw_tabs(&self, f: &mut Frame, r: Rect) {
        for t in self.tabs(r.width) {
            let st = if t.buf == self.cur {
                self.styles.status
            } else {
                self.styles.muted
            };
            f.render_widget(
                Paragraph::new(Span::styled(t.label, st)),
                Rect::new(r.x + t.x, r.y, t.width, 1),
            );
        }
    }

    fn draw_tree(&mut self, f: &mut Frame, r: Rect) {
        let st = self.styles;
        let rows = self.tree.rows();
        // Row 0 = root name; the rest scroll under it.
        let h = r.height.saturating_sub(1) as usize;
        self.tree_sel = self.tree_sel.min(rows.len().saturating_sub(1));
        if self.tree_sel < self.tree_scroll {
            self.tree_scroll = self.tree_sel;
        } else if h > 0 && self.tree_sel >= self.tree_scroll + h {
            self.tree_scroll = self.tree_sel + 1 - h;
        }
        let w = r.width.saturating_sub(1) as usize;
        let marks: Vec<_> = rows
            .iter()
            .map(|row| self.git_mark(&row.path, row.is_dir))
            .collect();
        let root = self
            .root
            .file_name()
            .map_or_else(|| "/".into(), |n| n.to_string_lossy().into_owned());
        let mut lines = vec![Line::from(Span::styled(format!(" {root}/"), st.bold))];
        for (i, row) in rows.iter().enumerate().skip(self.tree_scroll).take(h) {
            let mark = if !row.is_dir {
                "  "
            } else if row.open {
                "▾ "
            } else {
                "▸ "
            };
            let mut t = format!(
                " {}{mark}{}",
                "  ".repeat(row.depth.saturating_sub(1)),
                row.name
            );
            // A git mark takes the two cells at the right edge.
            let tw = w.saturating_sub(if marks[i].is_some() { 2 } else { 0 });
            t = t.chars().take(tw).collect();
            let pad = tw.saturating_sub(t.chars().count());
            t.push_str(&" ".repeat(pad));
            let style = if i != self.tree_sel {
                if row.is_dir { st.bold } else { st.fg }
            } else if self.focus == Focus::Tree {
                st.sel
            } else {
                st.sel_dim
            };
            let mut spans = vec![Span::styled(t, style)];
            if let Some((c, color)) = marks[i] {
                // The selected row keeps its own colours (contrast).
                let color = if i == self.tree_sel { style } else { color };
                spans.push(Span::styled(format!(" {c}"), color));
            }
            lines.push(Line::from(spans));
        }
        f.render_widget(
            Paragraph::new(lines),
            Rect::new(r.x, r.y, r.width - 1, r.height),
        );
        let sep: Vec<Line> = (0..r.height)
            .map(|_| Line::from(Span::styled("│", st.muted)))
            .collect();
        f.render_widget(
            Paragraph::new(sep),
            Rect::new(r.x + r.width - 1, r.y, 1, r.height),
        );
    }

    fn draw_editor(&mut self, f: &mut Frame, r: Rect) {
        let st = self.styles;
        let now = self.now();
        let focused = self.focus == Focus::Editor && !self.output_focused();
        let visual = self.visual_head();
        let (rnu, wrap) = (self.vim.rnu, self.vim.wrap);
        let pair = if focused { self.match_bracket() } else { None };
        if self.bufs.get(self.cur).is_none() {
            return self.draw_start(f, r);
        }
        let Some(b) = self.bufs.get_mut(self.cur) else {
            return;
        };
        let digits = b.editor.buffer().line_count().to_string().len().max(3);
        let gutter = digits as u16 + 1;
        let text_w = r.width.saturating_sub(gutter) as usize;
        b.resize(text_w.max(1), r.height as usize, now);
        if b.editor.options().wrap != wrap {
            let o = b.editor.options();
            b.editor.set_options(Options { wrap, ..o });
            b.hscroll = 0;
        }
        b.sync_hl();
        self.hunks();
        let Some(b) = self.bufs.get_mut(self.cur) else {
            return;
        };
        self.hit.editor = r;
        self.hit.text_x = r.x + gutter;
        let frame = b.editor.frame();
        let starts: Vec<usize> = (0..frame.rows.len())
            .map(|i| b.editor.row_start(i))
            .collect();
        let cursor_line = visual.map_or(b.editor.sel().head.line, |p| p.line);
        let caret = match visual {
            Some(p) => (0..frame.rows.len())
                .rfind(|&i| frame.rows[i].line == p.line && starts[i] <= p.col)
                .map(|i| {
                    let line = b.editor.buffer().line(p.line);
                    (i, str_cells(&line[starts[i]..p.col]))
                }),
            None => frame
                .rows
                .iter()
                .enumerate()
                .find_map(|(i, row)| row.caret_cell.map(|c| (i, c))),
        };
        // Keep the caret column visible.
        if let (false, Some((_, c))) = (wrap, caret) {
            if c < b.hscroll {
                b.hscroll = c;
            } else if c >= b.hscroll + text_w {
                b.hscroll = c + 1 - text_w.max(1);
            }
        }
        let mut lines = Vec::with_capacity(frame.rows.len());
        for (ri, row) in frame.rows.iter().enumerate() {
            let mut spans = Vec::new();
            let num = if row.continued {
                String::new()
            } else if rnu && row.line != cursor_line {
                row.line.abs_diff(cursor_line).to_string()
            } else {
                (row.line + 1).to_string()
            };
            spans.push(Span::styled(format!("{num:>d$}", d = digits), st.muted));
            let n = b.editor.buffer().line_count();
            let sign = git::sign(b.git_hunks(), row.line, n).filter(|_| !row.continued);
            spans.push(match sign {
                Some('+') => Span::styled("+", st.ok),
                Some('~') => Span::styled("~", st.warn),
                Some(_) => Span::styled("_", st.danger),
                None => Span::styled(" ", st.muted),
            });
            let text = b.editor.buffer().line(row.line);
            let toks =
                b.hl.as_ref()
                    .map(|c| c.spans(row.line, text))
                    .unwrap_or_default();
            // Cells = (grapheme, style) per display cell: tabs expanded, wide graphemes take
            // `grapheme_cells` cells (the tail cells are None); then cut to the visible window.
            let kinds: Vec<SpanKind> = row
                .spans
                .iter()
                .flat_map(|(k, t)| t.chars().map(move |_| *k))
                .collect();
            let mut cells: Vec<(Option<String>, Style)> = Vec::with_capacity(text.len());
            let mut si = 0;
            let mut kc = 0;
            let mut bi = starts[ri];
            let row_end = match frame.rows.get(ri + 1) {
                Some(next) if next.line == row.line => starts[ri + 1],
                _ if wrap => b.editor.row_end(ri),
                _ => text.len(),
            };
            let text = b.editor.buffer().line(row.line);
            while bi < row_end {
                let end = next_boundary(text, bi).max(bi + 1).min(text.len());
                let g = &text[bi..end];
                while si < toks.len() && toks[si].end <= bi {
                    si += 1;
                }
                let tok = toks
                    .get(si)
                    .filter(|s| s.start <= bi)
                    .map_or(Tok::Plain, |s| s.tok);
                let base = st.tok(tok);
                let w = grapheme_cells(g);
                let n_chars = if g == "\t" { w } else { g.chars().count() };
                let matched = pair == Some(Pos::new(row.line, bi));
                for c in 0..w {
                    let kind = kinds.get(kc + if g == "\t" { c } else { 0 }).copied();
                    let style = match kind {
                        Some(SpanKind::Selection) => base.add_modifier(Modifier::REVERSED),
                        Some(SpanKind::Match) => base.add_modifier(Modifier::UNDERLINED),
                        Some(SpanKind::MatchCurrent) => {
                            base.add_modifier(Modifier::UNDERLINED | Modifier::REVERSED)
                        }
                        _ => base,
                    };
                    let style = if matched {
                        style.add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
                    } else {
                        style
                    };
                    let sym = if c > 0 {
                        (g == "\t").then(|| " ".to_string())
                    } else if g == "\t" {
                        Some(" ".to_string())
                    } else {
                        Some(g.to_string())
                    };
                    cells.push((sym, style));
                }
                kc += n_chars;
                bi = end;
            }
            let mut cur: Option<(Style, String)> = None;
            for (n, (sym, style)) in cells.iter().skip(b.hscroll).take(text_w).enumerate() {
                let sym = match sym {
                    Some(s) => s.as_str(),
                    None if n == 0 => " ", // cut through a wide grapheme
                    None => "",
                };
                match &mut cur {
                    Some((s, t)) if s == style => t.push_str(sym),
                    _ => {
                        if let Some((s, t)) = cur.take() {
                            spans.push(Span::styled(t, s));
                        }
                        cur = Some((*style, sym.to_string()));
                    }
                }
            }
            if let Some((s, t)) = cur {
                spans.push(Span::styled(t, s));
            }
            lines.push(Line::from(spans));
        }
        f.render_widget(Paragraph::new(lines), r);
        if let (true, Some((i, c)), None) = (focused, caret, &self.overlay) {
            let x = r.x
                + gutter
                + (c.saturating_sub(self.bufs[self.cur].hscroll) as u16).min(text_w as u16);
            f.set_cursor_position(Position::new(
                x.min(r.right().saturating_sub(1)),
                r.y + i as u16,
            ));
            self.draw_completion(f, r, x.min(r.right().saturating_sub(1)), r.y + i as u16);
        }
    }

    /// Mode label for the status line (editor modes override).
    fn mode_label(&self) -> &'static str {
        if self.output_focused() {
            return "OUTPUT";
        }
        match self.focus {
            Focus::Tree => "TREE",
            Focus::Editor => match self.vim.mode {
                Mode::Normal => "NORMAL",
                Mode::Insert => "INSERT",
                Mode::Visual => "VISUAL",
                Mode::VisualLine => "VISUAL LINE",
            },
        }
    }

    fn status_line(&self, width: u16) -> Line<'static> {
        let st = self.styles;
        let mut left = format!(" {} ", self.mode_label());
        let mut right = String::new();
        if let Some(b) = self.current() {
            let p = b.path.strip_prefix(&self.root).unwrap_or(&b.path);
            left.push_str(&p.display().to_string());
            if b.dirty() {
                left.push_str(" [+]");
            }
            if b.read_only {
                left.push_str(" [RO]");
            }
            let (l, c) = match self.visual_head() {
                Some(p) => (
                    p.line,
                    b.editor.buffer().line(p.line)[..p.col].chars().count(),
                ),
                None => b.editor.cursor_chars(),
            };
            right = format!("{}:{} ", l + 1, c + 1);
        }
        let git = self.git_label();
        if !git.is_empty() {
            right = format!("{git}  {right}");
        }
        if !self.msg.is_empty() {
            left.push_str("  ");
            left.push_str(&self.msg);
        }
        let w = width as usize;
        let pad = w.saturating_sub(left.chars().count() + right.chars().count());
        let mut s = format!("{left}{}{right}", " ".repeat(pad));
        s = s.chars().take(w).collect();
        Line::from(Span::styled(s, st.status))
    }
}
