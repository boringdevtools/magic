//! Shared TUI plumbing for `env`, `repo` and `run`.
//!
//! Contract: ee/eee print shell code on stdout that a wrapper evals, so every
//! pixel here is drawn on `/dev/tty`, never stdout. `cascivo_tui::run` is
//! hardwired to stdout (`ratatui::try_init`), so we drive a ratatui `Terminal`
//! over a `/dev/tty` handle ourselves and take colours from the cascivo theme
//! (`CASCIVO_THEME`, colour depth from `NO_COLOR`/`COLORTERM`).

pub mod util;

use std::fs::{File, OpenOptions};
use std::io;

use cascivo_tui::{Role, Theme, theme::ColorDepth};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::cursor::{Hide, Show};
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

/// Styles derived from the cascivo theme.
#[derive(Clone, Copy)]
pub struct Palette {
    pub muted: Style,
    pub sel: Style,
    pub ok: Style,
    pub bold: Style,
}

impl Palette {
    pub fn from_theme(theme: &Theme) -> Self {
        let bold = Style::new().add_modifier(Modifier::BOLD);
        let sel = if theme.depth() == ColorDepth::None {
            bold.add_modifier(Modifier::REVERSED)
        } else {
            bold.fg(theme.color(Role::AccentFg))
                .bg(theme.color(Role::Accent))
        };
        Self {
            muted: Style::new().fg(theme.color(Role::Muted)),
            sel,
            ok: Style::new().fg(theme.color(Role::Success)),
            bold,
        }
    }

    pub fn from_env() -> Self {
        let theme = std::env::var("CASCIVO_THEME")
            .ok()
            .and_then(|n| Theme::by_name(&n).cloned())
            .unwrap_or_default()
            .quantize(ColorDepth::from_env());
        Self::from_theme(&theme)
    }
}

/// One frame: header row, separator, body rows, footer.
pub struct Screen {
    pub header: Line<'static>,
    pub rows: Vec<Line<'static>>,
    pub footer: String,
    /// Column to park the cursor on the header row (shows the cursor).
    pub cursor: Option<u16>,
}

/// Body rows available for a terminal of `height` rows.
pub fn body_height(height: u16) -> usize {
    height.saturating_sub(3) as usize
}

/// Clear the screen and force a full repaint without `Terminal::clear`, which asks the
/// backend for the cursor position (`ESC[6n` on stdout, reply from stdin): stdout is
/// captured by the shell wrappers' `$(...)`, so that leaks the query into eval.
fn clear_screen<B: ratatui::backend::Backend>(term: &mut Terminal<B>) -> Result<(), B::Error> {
    let size = term.get_frame().area();
    // Resizing clears the region (no cursor query for a fullscreen viewport) and the
    // zero-size hop drops the stale "previous" buffer so every cell is redrawn.
    term.resize(Rect::new(0, 0, 0, 0))?;
    term.resize(Rect::new(0, 0, size.width, size.height))
}

/// A ratatui terminal on `/dev/tty`: raw mode + alternate screen, restored on drop.
pub struct Tty {
    term: Terminal<CrosstermBackend<File>>,
    pub pal: Palette,
    active: bool,
}

impl Tty {
    pub fn open() -> io::Result<Self> {
        let file = OpenOptions::new().read(true).write(true).open("/dev/tty")?;
        let term = Terminal::new(CrosstermBackend::new(file))?;
        let mut t = Self {
            term,
            pal: Palette::from_env(),
            active: false,
        };
        t.resume()?;
        Ok(t)
    }

    /// Leave the alternate screen and raw mode (e.g. to run an editor).
    pub fn suspend(&mut self) -> io::Result<()> {
        if self.active {
            self.active = false;
            execute!(self.term.backend_mut(), LeaveAlternateScreen, Show)?;
            disable_raw_mode()?;
        }
        Ok(())
    }

    /// Re-enter the alternate screen and raw mode, forcing a full repaint.
    pub fn resume(&mut self) -> io::Result<()> {
        if !self.active {
            enable_raw_mode()?;
            self.active = true;
            execute!(self.term.backend_mut(), EnterAlternateScreen, Hide)?;
            clear_screen(&mut self.term)?;
        }
        Ok(())
    }

    pub fn size(&self) -> io::Result<(u16, u16)> {
        let s = self.term.size()?;
        Ok((s.width, s.height))
    }

    /// Draws a window that is no [`Screen`].
    pub fn paint(
        &mut self,
        draw: impl FnOnce(&mut ratatui::Frame<'_>, &Palette),
    ) -> io::Result<()> {
        let pal = self.pal;
        self.term.draw(|f| draw(f, &pal))?;
        Ok(())
    }

    pub fn draw(&mut self, screen: &Screen) -> io::Result<()> {
        let muted = self.pal.muted;
        self.term.draw(|f| {
            let a = f.area();
            let row = |y: u16, h: u16| Rect::new(a.x, a.y + y, a.width, h);
            f.render_widget(Paragraph::new(screen.header.clone()), row(0, 1));
            let sep = "─".repeat((a.width as usize).saturating_sub(4));
            f.render_widget(
                Paragraph::new(Span::styled(format!("  {sep}"), muted)),
                row(1, 1),
            );
            let body_h = a.height.saturating_sub(3);
            f.render_widget(
                Paragraph::new(screen.rows.clone()),
                row(2, body_h.min(a.height.saturating_sub(2))),
            );
            if a.height > 0 {
                f.render_widget(
                    Paragraph::new(Span::styled(screen.footer.clone(), muted)),
                    row(a.height - 1, 1),
                );
            }
            if let Some(c) = screen.cursor {
                f.set_cursor_position(Position::new(a.x + c, a.y));
            }
        })?;
        Ok(())
    }
}

impl Drop for Tty {
    fn drop(&mut self) {
        let _ = self.suspend();
    }
}

/// Block for the next key press; `None` for resize/other events (caller redraws).
pub fn read_key() -> io::Result<Option<KeyEvent>> {
    Ok(match event::read()? {
        Event::Key(k) if k.kind == KeyEventKind::Press => Some(k),
        _ => None,
    })
}

/// More input is there already.
pub fn key_waits() -> io::Result<bool> {
    event::poll(std::time::Duration::ZERO)
}

/// True for Ctrl+`c`.
pub fn is_ctrl(k: &KeyEvent, c: char) -> bool {
    k.code == KeyCode::Char(c) && k.modifiers.contains(KeyModifiers::CONTROL)
}

/// Write a confirmation line to the terminal (stdout stays reserved for eval).
pub fn tty_message(msg: &str) {
    use std::io::Write;
    if let Ok(mut tty) = OpenOptions::new().write(true).open("/dev/tty") {
        let _ = tty.write_all(format!("\r\n  {msg}\r\n").as_bytes());
    }
}

/// Filter query + selection + scroll state shared by every picker.
#[derive(Default, Debug)]
pub struct ListNav {
    pub query: String,
    pub selection: usize,
    pub scroll_offset: usize,
}

impl ListNav {
    pub fn reset_view(&mut self) {
        self.selection = 0;
        self.scroll_offset = 0;
    }

    pub fn clamp_selection(&mut self, len: usize) {
        if len == 0 {
            self.selection = 0;
        } else if self.selection >= len {
            self.selection = len - 1;
        }
    }

    pub fn adjust_scroll(&mut self, list_height: usize) {
        if list_height == 0 {
            self.scroll_offset = 0;
        } else if self.selection < self.scroll_offset {
            self.scroll_offset = self.selection;
        } else if self.selection >= self.scroll_offset + list_height {
            self.scroll_offset = self.selection - list_height + 1;
        }
    }

    /// Handle Up/Down/Backspace/typing; `len` is the filtered list length.
    /// Returns true if the key was consumed.
    pub fn handle(&mut self, k: &KeyEvent, len: usize) -> bool {
        match k.code {
            KeyCode::Up => self.selection = self.selection.saturating_sub(1),
            KeyCode::Down => {
                if len > 0 && self.selection < len - 1 {
                    self.selection += 1;
                }
            }
            KeyCode::Backspace => {
                self.query.pop();
                self.reset_view();
            }
            KeyCode::Char(c)
                if k.modifiers == KeyModifiers::NONE || k.modifiers == KeyModifiers::SHIFT =>
            {
                self.query.push(c);
                self.reset_view();
            }
            _ => return false,
        }
        true
    }

    /// Header row: `  > query`, bold.
    pub fn header(&self, pal: &Palette) -> Line<'static> {
        Line::from(Span::styled(format!("  > {}", self.query), pal.bold))
    }

    pub fn cursor_col(&self) -> u16 {
        4 + self.query.chars().count() as u16
    }
}

/// A list row: `  text` (highlighted when selected) followed by a muted suffix.
pub fn row_line(pal: &Palette, text: &str, suffix: &str, selected: bool) -> Line<'static> {
    let main = format!("  {text}");
    let main = if selected {
        Span::styled(main, pal.sel)
    } else {
        Span::raw(main)
    };
    Line::from(vec![main, Span::styled(suffix.to_string(), pal.muted)])
}

/// Usage report body: `  name  count  ████`, scrolled and clipped to the body.
pub fn report_rows(
    pal: &Palette,
    entries: &[(String, u64)],
    scroll: usize,
    width: u16,
    height: u16,
) -> Vec<Line<'static>> {
    let max_count = entries.iter().map(|(_, c)| *c).max().unwrap_or(0);
    let name_w = entries
        .iter()
        .map(|(n, _)| n.chars().count())
        .max()
        .unwrap_or(0);
    let count_w = if max_count > 0 {
        max_count.to_string().len()
    } else {
        1
    };
    let budget = (width as usize).saturating_sub(2 + name_w + 2 + count_w + 2);
    entries
        .iter()
        .skip(scroll)
        .take(body_height(height))
        .map(|(name, count)| {
            let bar_len = if max_count > 0 {
                (*count as f64 / max_count as f64 * budget as f64).round() as usize
            } else {
                0
            };
            Line::from(vec![
                Span::raw(format!("  {name:name_w$}  ")),
                Span::styled(format!("{count:>count_w$}  "), pal.muted),
                Span::styled("█".repeat(bar_len), pal.ok),
            ])
        })
        .collect()
}

/// Report screen (title, bars, back/scroll footer).
pub fn report_screen(
    pal: &Palette,
    title: &str,
    entries: &[(String, u64)],
    scroll: usize,
    width: u16,
    height: u16,
) -> Screen {
    Screen {
        header: Line::from(Span::styled(format!("  {title}"), pal.bold)),
        rows: report_rows(pal, entries, scroll, width, height),
        footer: "  ← esc back  ↑↓ scroll".to_string(),
        cursor: None,
    }
}

/// Scroll a report/preview by one line; `total` is the line count.
pub fn scroll_key(k: &KeyEvent, scroll: &mut usize, total: usize, height: u16) {
    match k.code {
        KeyCode::Up => *scroll = scroll.saturating_sub(1),
        KeyCode::Down if *scroll + body_height(height) < total => *scroll += 1,
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nav_with(selection: usize, scroll: usize) -> ListNav {
        ListNav {
            selection,
            scroll_offset: scroll,
            ..Default::default()
        }
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn clamp_selection_pulls_back_into_range() {
        let mut n = nav_with(2, 0);
        n.clamp_selection(0);
        assert_eq!(n.selection, 0);
        let mut n = nav_with(2, 0);
        n.clamp_selection(2);
        assert_eq!(n.selection, 1);
    }

    #[test]
    fn clamp_selection_leaves_valid_selection_untouched() {
        let mut n = nav_with(1, 0);
        n.clamp_selection(3);
        assert_eq!(n.selection, 1);
    }

    #[test]
    fn adjust_scroll_scrolls_down_when_selection_passes_view() {
        let mut n = nav_with(4, 0);
        n.adjust_scroll(2);
        assert_eq!(n.scroll_offset, 3);
    }

    #[test]
    fn adjust_scroll_scrolls_up_when_selection_moves_above_view() {
        let mut n = nav_with(1, 3);
        n.adjust_scroll(2);
        assert_eq!(n.scroll_offset, 1);
    }

    #[test]
    fn handle_types_edits_and_navigates() {
        let mut n = ListNav::default();
        assert!(n.handle(&key(KeyCode::Char('a')), 3));
        assert!(n.handle(&key(KeyCode::Char('b')), 3));
        assert_eq!(n.query, "ab");
        assert!(n.handle(&key(KeyCode::Backspace), 3));
        assert_eq!(n.query, "a");
        n.handle(&key(KeyCode::Down), 3);
        n.handle(&key(KeyCode::Down), 3);
        n.handle(&key(KeyCode::Down), 3);
        assert_eq!(n.selection, 2);
        n.handle(&key(KeyCode::Up), 3);
        assert_eq!(n.selection, 1);
        assert!(!n.handle(&key(KeyCode::Enter), 3));
        let ctrl = KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL);
        assert!(!n.handle(&ctrl, 3));
    }

    #[test]
    fn report_rows_scale_bars_to_max() {
        let pal = Palette::from_theme(&Theme::default());
        let e = vec![("big".to_string(), 10), ("small".to_string(), 5)];
        let rows = report_rows(&pal, &e, 0, 40, 10);
        assert_eq!(rows.len(), 2);
        let bar = |l: &Line| l.spans[2].content.chars().count();
        assert!(bar(&rows[0]) > bar(&rows[1]));
        assert_eq!(report_rows(&pal, &e, 1, 40, 10).len(), 1);
    }

    #[test]
    fn scroll_key_is_bounded() {
        let mut s = 0;
        scroll_key(&key(KeyCode::Up), &mut s, 10, 10);
        assert_eq!(s, 0);
        scroll_key(&key(KeyCode::Down), &mut s, 10, 10);
        assert_eq!(s, 1);
        scroll_key(&key(KeyCode::Down), &mut s, 7, 10);
        assert_eq!(s, 1);
    }

    use ratatui::backend::{Backend, ClearType, TestBackend, WindowSize};
    use ratatui::buffer::Cell;
    use ratatui::layout::Size;

    /// TestBackend that panics on a cursor query (crossterm sends `ESC[6n` for it).
    struct NoCursorQuery(TestBackend);
    impl Backend for NoCursorQuery {
        type Error = <TestBackend as Backend>::Error;
        fn draw<'a, I: Iterator<Item = (u16, u16, &'a Cell)>>(
            &mut self,
            c: I,
        ) -> Result<(), Self::Error> {
            self.0.draw(c)
        }
        fn hide_cursor(&mut self) -> Result<(), Self::Error> {
            self.0.hide_cursor()
        }
        fn show_cursor(&mut self) -> Result<(), Self::Error> {
            self.0.show_cursor()
        }
        fn get_cursor_position(&mut self) -> Result<Position, Self::Error> {
            panic!("cursor position queried")
        }
        fn set_cursor_position<P: Into<Position>>(&mut self, p: P) -> Result<(), Self::Error> {
            self.0.set_cursor_position(p)
        }
        fn clear(&mut self) -> Result<(), Self::Error> {
            self.0.clear()
        }
        fn clear_region(&mut self, t: ClearType) -> Result<(), Self::Error> {
            self.0.clear_region(t)
        }
        fn size(&self) -> Result<Size, Self::Error> {
            self.0.size()
        }
        fn window_size(&mut self) -> Result<WindowSize, Self::Error> {
            self.0.window_size()
        }
        fn flush(&mut self) -> Result<(), Self::Error> {
            self.0.flush()
        }
    }

    /// Regression: `ee`/`eee` printed "cursor position could not be read" because
    /// `Terminal::clear` queried the cursor via the process stdout/stdin.
    #[test]
    fn clear_screen_never_queries_cursor() {
        let mut term = Terminal::new(NoCursorQuery(TestBackend::new(10, 4))).unwrap();
        clear_screen(&mut term).unwrap();
    }
}
