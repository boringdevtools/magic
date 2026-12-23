//! The one popup look: own surface, rounded border, title on top, key hints below.

use super::style::Styles;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Padding};

/// Empty `r` in `style`, including wide characters that reach into it from the left.
pub(crate) fn wipe(f: &mut Frame, r: Rect, style: Style) {
    let r = r.intersection(f.area());
    f.render_widget(Clear, r);
    let left = f.area().x;
    let buf = f.buffer_mut();
    buf.set_style(r, style);
    if r.x > left && r.width > 0 {
        for y in r.top()..r.bottom() {
            let cell = &mut buf[(r.x - 1, y)];
            if Span::raw(cell.symbol()).width() > 1 {
                cell.set_symbol(" ");
            }
        }
    }
}

/// Draw the frame over `r` and return the area for the content. An area too small for a frame
/// is only emptied and returned whole.
pub(crate) fn popup(f: &mut Frame, st: &Styles, r: Rect, title: &str, hints: &str) -> Rect {
    let r = r.intersection(f.area());
    wipe(f, r, st.surface);
    if r.width < 6 || r.height < 3 {
        return r;
    }
    let mut block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(st.border)
        .padding(Padding::horizontal(1))
        .title_top(Line::styled(format!(" {title} "), st.title));
    if !hints.is_empty() {
        block = block.title_bottom(Line::styled(format!(" {hints} "), st.surface_muted));
    }
    let inner = block.inner(r);
    f.render_widget(block, r);
    inner
}
