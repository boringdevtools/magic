//! Drawing: tree, editor (gutter + highlight + cursor), status line, bottom bar (when needed).

use super::git;
use super::picker::clip;
use super::style::tint;
use super::vim::Mode;
use super::{App, Focus, Overlay};
use crate::hl::{Lang, Tok};
use palette_edit::pos::next_boundary;
use palette_edit::wrap::{grapheme_cells, str_cells};
use palette_edit::{Options, Pos, SpanKind};
use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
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
        let (text, cursor) = self.bar_text();
        // The bar takes a row only when there is something in it.
        let bar_h = u16::from(!text.is_empty() || cursor.is_some());
        let body_h = a.height - 1 - bar_h;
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
            Paragraph::new(self.status_line(a.width)).style(self.styles.status),
            Rect::new(a.x, a.y + body_h, a.width, 1),
        );
        if bar_h > 0 {
            let bar = Rect::new(a.x, a.y + body_h + 1, a.width, 1);
            f.render_widget(Clear, bar);
            f.render_widget(Paragraph::new(Span::styled(text, self.styles.fg)), bar);
            if let Some(c) = cursor {
                f.set_cursor_position(Position::new(bar.x + c.min(bar.width - 1), bar.y));
            }
        }
        self.draw_picker(f);
        self.draw_peek(f);
        self.draw_replace(f, Rect::new(a.x, a.y, a.width, body_h));
        self.draw_help(f, Rect::new(a.x, a.y, a.width, body_h));
    }

    /// Text of the bottom bar and its cursor column; empty and `None` = no bar.
    fn bar_text(&self) -> (String, Option<u16>) {
        let typed = |t: String| {
            let c = t.chars().count() as u16;
            (t, Some(c))
        };
        match &self.overlay {
            Some(Overlay::Prompt(p)) => typed(format!("{}{}", p.label, p.text)),
            Some(Overlay::Picker(_) | Overlay::Peek(_) | Overlay::Help(_)) => (String::new(), None),
            Some(Overlay::Replace(r)) => r.bar(),
            None => match &self.vim.bar {
                Some(b) => typed(format!("{}{}", b.kind, b.text)),
                // The which-key popup says it already.
                None if self.leader => (String::new(), None),
                None => (self.git.blame.clone(), None),
            },
        }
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
                let dirty = if b.dirty() { " ●" } else { "" };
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
        let st = self.styles;
        f.buffer_mut().set_style(r, st.surface);
        // The active tab sits on the editor's own background.
        let active = Style::new()
            .fg(Color::Reset)
            .bg(Color::Reset)
            .add_modifier(Modifier::BOLD);
        for t in self.tabs(r.width) {
            let line = if t.buf == self.cur {
                // The bar takes the label's leading blank, so widths (and clicks) stay.
                Line::from(vec![
                    Span::styled("▎", active.patch(st.bar)),
                    Span::styled(t.label.chars().skip(1).collect::<String>(), active),
                ])
            } else {
                Line::from(Span::styled(t.label, st.surface_muted))
            };
            f.render_widget(Paragraph::new(line), Rect::new(r.x + t.x, r.y, t.width, 1));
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
        let root = self
            .root
            .file_name()
            .map_or_else(|| "/".into(), |n| n.to_string_lossy().into_owned());
        let mut lines = vec![Line::from(Span::styled(
            format!(" {root}/"),
            st.muted.add_modifier(Modifier::BOLD),
        ))];
        for (i, row) in rows.iter().enumerate().skip(self.tree_scroll).take(h) {
            let selected = i == self.tree_sel;
            let base = match (selected, self.focus == Focus::Tree) {
                (false, _) => Style::new(),
                (true, true) => st.sel,
                (true, false) => st.sel_dim,
            };
            let git = self.git_mark(&row.path, row.is_dir);
            // A git mark takes the right edge: blank, letter, blank before the separator.
            let tw = w.saturating_sub(if git.is_some() { 3 } else { 0 });
            let guides = clip(&"│ ".repeat(row.depth), tw.saturating_sub(1));
            let used = 1 + Span::raw(guides.as_str()).width();
            let mark = if !row.is_dir {
                "  "
            } else if row.open {
                "▾ "
            } else {
                "▸ "
            };
            let name = clip(&format!("{mark}{}", row.name), tw.saturating_sub(used));
            let pad = tw.saturating_sub(used + Span::raw(name.as_str()).width());
            // The selection is a subtle background, so git colours stay; other names take
            // its colours (contrast).
            let color = |c: Style| match selected {
                false => c,
                true if c.fg.is_none() || c.fg == base.bg => base,
                true => base.patch(c),
            };
            let name_style = match git {
                _ if row.is_dir && selected => base,
                _ if row.is_dir => st.dir,
                Some((_, c)) => color(c),
                None if selected => base,
                None => st.fg,
            };
            let mut spans = vec![
                if selected {
                    Span::styled("▌", base.patch(st.bar))
                } else {
                    Span::raw(" ")
                },
                Span::styled(guides, base.patch(st.sep)),
                Span::styled(name, name_style),
                Span::styled(" ".repeat(pad), base),
            ];
            if let Some((c, style)) = git {
                spans.push(Span::styled(format!(" {c} "), color(style)));
            }
            lines.push(Line::from(spans));
        }
        f.render_widget(
            Paragraph::new(lines),
            Rect::new(r.x, r.y, r.width - 1, r.height),
        );
        let sep: Vec<Line> = (0..r.height)
            .map(|_| Line::from(Span::styled("│", st.sep)))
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
        let newlines = self.visual_newlines();
        let (rnu, wrap) = (self.vim.rnu, self.vim.wrap);
        let pair = if focused { self.match_bracket() } else { None };
        if self.bufs.get(self.cur).is_none() {
            return self.draw_start(f, r);
        }
        let Some(b) = self.bufs.get_mut(self.cur) else {
            return;
        };
        let digits = b.editor.buffer().line_count().to_string().len().max(3);
        // Number, sign, one blank.
        let gutter = digits as u16 + 2;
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
        let n = b.editor.buffer().line_count();
        // Screen cell of the matching bracket, styled after the cursor line.
        let mut pair_at = None;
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
            let nr = if row.line == cursor_line {
                st.line_nr_cur
            } else {
                st.line_nr
            };
            spans.push(Span::styled(format!("{num:>d$}", d = digits), nr));
            let sign = git::sign(b.git_hunks(), row.line, n).filter(|_| !row.continued);
            // Without colours the bars would look alike.
            let bars = st.ok.fg.is_some();
            let pick = |bar, plain| if bars { bar } else { plain };
            spans.push(match sign {
                Some('+') => Span::styled(pick("▎", "+"), st.ok),
                Some('~') => Span::styled(pick("▎", "~"), st.warn),
                Some(_) => Span::styled(pick("▁", "_"), st.danger),
                None => Span::raw(" "),
            });
            spans.push(Span::raw(" "));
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
                        Some(SpanKind::Selection) => base.patch(st.selection),
                        Some(SpanKind::Match) => base.add_modifier(Modifier::UNDERLINED),
                        Some(SpanKind::MatchCurrent) => {
                            base.add_modifier(Modifier::UNDERLINED | Modifier::REVERSED)
                        }
                        _ => base,
                    };
                    if matched && c == 0 {
                        let at = cells.len().checked_sub(b.hscroll).filter(|&x| x < text_w);
                        pair_at = at.map(|x| (x as u16, ri as u16));
                    }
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
            // A selected newline shows as one cell, so empty lines are visible.
            if row_end == text.len() && newlines.is_some_and(|(a, b)| (a..=b).contains(&row.line)) {
                cells.push((Some(" ".to_string()), st.selection));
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
        // Under the text: only the background changes, across the whole row.
        for (i, row) in frame.rows.iter().enumerate().take(r.height as usize) {
            if row.line == cursor_line {
                let line = Rect::new(r.x, r.y + i as u16, r.width, 1);
                tint(f.buffer_mut(), line, st.cursor_line);
            }
        }
        if let Some((x, y)) = pair_at {
            let cell = Rect::new(r.x + gutter + x, r.y + y, 1, 1);
            f.buffer_mut().set_style(cell.intersection(r), st.bracket);
        }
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
        let w = width as usize;
        let cells = |s: &str| Span::raw(s).width();
        let mode = self.mode_label();
        let block = match mode {
            "NORMAL" => st.mode_normal,
            "INSERT" => st.mode_insert,
            "VISUAL" | "VISUAL LINE" => st.mode_visual,
            _ => st.mode_tree,
        };
        // 16 colours may give both the same grey.
        let muted = if st.muted.fg.is_some() && st.muted.fg == st.status.bg {
            Style::new()
        } else {
            st.muted
        };
        let mut left = vec![Span::styled(format!(" {mode} "), block), Span::raw(" ")];
        // Messages ask for a key press: the path gives way to them.
        let msg_w = match self.msg.is_empty() {
            true => 0,
            false => cells(&self.msg) + 2,
        };
        let (mut lang, mut pos, mut percent) = (String::new(), String::new(), String::new());
        if let Some(b) = self.current() {
            let p = b.path.strip_prefix(&self.root).unwrap_or(&b.path);
            let name = p
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            let mut dir = p
                .parent()
                .filter(|d| !d.as_os_str().is_empty())
                .map_or_else(String::new, |d| {
                    let d = d.display().to_string();
                    let slash = if d.ends_with('/') { "" } else { "/" };
                    d + slash
                });
            let dirty = if b.dirty() { " ●" } else { "" };
            let ro = if b.read_only { " [RO]" } else { "" };
            // A long directory loses its front, never the file name.
            let used: usize = left.iter().map(Span::width).sum();
            let taken = used + cells(&name) + cells(dirty) + cells(ro) + msg_w;
            let room = w.saturating_sub(taken);
            if cells(&dir) > room {
                let mut tail = dir.as_str();
                while !tail.is_empty() && cells(tail) + 1 > room {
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
            left.push(Span::styled(dir, muted));
            left.push(Span::raw(name));
            left.push(Span::styled(dirty, st.warn));
            left.push(Span::raw(ro));
            lang = b.hl.as_ref().map_or("", |c| lang_name(c.lang())).into();
            let (l, c) = match self.visual_head() {
                Some(p) => (
                    p.line,
                    b.editor.buffer().line(p.line)[..p.col].chars().count(),
                ),
                None => b.editor.cursor_chars(),
            };
            pos = format!("{}:{}", l + 1, c + 1);
            let text = b.editor.buffer();
            let mut n = text.line_count();
            if n > 1 && text.line(n - 1).is_empty() {
                n -= 1;
            }
            percent = format!("{}%", (l + 1).min(n) * 100 / n.max(1));
        }
        if !self.msg.is_empty() {
            left.push(Span::raw(format!("  {}", self.msg)));
        }
        // Shown left to right; kept in the order of `rank` while they fit.
        let parts = [self.git_label(), lang, pos, percent];
        let rank = [2, 0, 1, 3];
        let used: usize = left.iter().map(Span::width).sum();
        let mut keep = [false; 4];
        let mut taken = 0;
        for i in rank {
            if parts[i].is_empty() {
                continue;
            }
            // Two blanks before each part, one after the last.
            let need = cells(&parts[i]) + 2;
            if used + taken + need + 1 > w {
                break;
            }
            taken += need;
            keep[i] = true;
        }
        let right: Vec<&str> = (0..4)
            .filter(|&i| keep[i])
            .map(|i| parts[i].as_str())
            .collect();
        if !right.is_empty() {
            let right = right.join("  ") + " ";
            let pad = w.saturating_sub(used + cells(&right));
            left.push(Span::raw(" ".repeat(pad)));
            left.push(Span::raw(right));
        }
        Line::from(left)
    }
}

fn lang_name(l: Lang) -> &'static str {
    match l {
        Lang::Ts => "TypeScript",
        Lang::Js => "JavaScript",
        Lang::Html => "HTML",
        Lang::Css => "CSS",
        Lang::Rust => "Rust",
        Lang::Bash => "Bash",
        Lang::Json => "JSON",
        Lang::Toml => "TOML",
        Lang::Yaml => "YAML",
    }
}
