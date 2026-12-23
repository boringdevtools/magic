//! Half/full page keys, `zz zt zb` and the matching bracket.

use super::motion::{self, Motion};
use super::parse::Mv;
use crate::app::App;
use palette_edit::{Pos, view};

/// Lines each way searched for the matching bracket.
const BRACKET_SPAN: usize = 2000;

impl App {
    /// Ctrl-d / u / f / b: cursor and view move together.
    pub(super) fn scroll_keys(&mut self, c: char, count: usize) {
        let from = self.point();
        let Some(b) = self.current_mut() else { return };
        let rows = b.editor.options().rows;
        let row = b.editor.caret_row().saturating_sub(b.editor.top());
        let step = if matches!(c, 'd' | 'u') {
            (rows / 2).max(1)
        } else {
            view::page(rows)
        };
        let step = step.saturating_mul(count.max(1));
        let line = if matches!(c, 'd' | 'f') {
            from.line.saturating_add(step).min(self.last_line())
        } else {
            from.line.saturating_sub(step)
        };
        let m = Mv::To(if line > from.line {
            Motion::Down
        } else {
            Motion::Up
        });
        let n = line.abs_diff(from.line);
        if n == 0 {
            return;
        }
        if let Some(t) = self.target(m, Some(n), from) {
            self.move_point(t.pos);
            self.keep_want(m, t.pos);
            if let Some(b) = self.current_mut() {
                b.editor.scroll_caret_to(row);
            }
        }
    }

    pub(super) fn z_key(&mut self, c: char) {
        let Some(b) = self.current_mut() else { return };
        let rows = b.editor.options().rows;
        let row = match c {
            't' => 0,
            'z' | '.' => rows / 2,
            'b' | '-' => rows.saturating_sub(1),
            _ => return,
        };
        b.editor.scroll_caret_to(row);
    }

    /// The bracket matching the one under the cursor.
    pub(in crate::app) fn match_bracket(&self) -> Option<Pos> {
        let p = self.point();
        let all = self.current()?.editor.buffer().lines();
        let lo = p.line.saturating_sub(BRACKET_SPAN);
        let hi = p.line.saturating_add(BRACKET_SPAN).min(all.len());
        let at = Pos::new(p.line - lo, p.col);
        motion::matching_bracket(all.get(lo..hi)?, at).map(|m| Pos::new(m.line + lo, m.col))
    }
}
