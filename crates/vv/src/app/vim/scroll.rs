//! Half/full page keys, `zz zt zb` and the matching bracket.

use super::motion;
use crate::app::App;
use palette_edit::{Pos, view};

/// Lines each way searched for the matching bracket.
const BRACKET_SPAN: usize = 2000;

impl App {
    /// Ctrl-d / u / f / b: cursor and view move together.
    pub(super) fn scroll_keys(&mut self, c: char, count: usize) {
        let Some(b) = self.current_mut() else { return };
        let rows = b.editor.options().rows;
        let row = b.editor.caret_row().saturating_sub(b.editor.top());
        let step = if matches!(c, 'd' | 'u') {
            (rows / 2).max(1)
        } else {
            view::page(rows)
        };
        let step = step.saturating_mul(count.max(1));
        if self.move_rows(step, matches!(c, 'd' | 'f'))
            && let Some(b) = self.current_mut()
        {
            b.editor.scroll_caret_to(row);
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
