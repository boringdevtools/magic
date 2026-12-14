//! Scroll arithmetic in visual rows. Owner: E1.3.

/// Largest useful `top`: the last row at the bottom edge.
pub fn max_top(total: usize, rows: usize) -> usize {
    total.saturating_sub(rows.max(1))
}

pub fn clamp_top(top: usize, total: usize, rows: usize) -> usize {
    top.min(max_top(total, rows))
}

/// `top` moved by `delta` rows, clamped.
pub fn scrolled(top: usize, delta: isize, total: usize, rows: usize) -> usize {
    clamp_top(top.saturating_add_signed(delta), total, rows)
}

/// The smallest scroll from `top` that shows global row `row`.
pub fn keep_visible(top: usize, row: usize, rows: usize) -> usize {
    let rows = rows.max(1);
    if row < top {
        row
    } else if row >= top + rows {
        row + 1 - rows
    } else {
        top
    }
}

/// Rows a PageUp/PageDown moves (one row of overlap).
pub fn page(rows: usize) -> usize {
    rows.saturating_sub(1).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view_scroll_table() {
        assert_eq!(scrolled(0, 5, 100, 10), 5);
        assert_eq!(scrolled(5, -50, 100, 10), 0);
        assert_eq!(scrolled(80, 50, 100, 10), 90);
        assert_eq!(scrolled(0, 3, 4, 10), 0);
        assert_eq!(clamp_top(7, 5, 10), 0);
    }

    #[test]
    fn view_keep_visible_table() {
        assert_eq!(keep_visible(10, 5, 8), 5);
        assert_eq!(keep_visible(10, 12, 8), 10);
        assert_eq!(keep_visible(10, 17, 8), 10);
        assert_eq!(keep_visible(10, 18, 8), 11);
        assert_eq!(keep_visible(0, 3, 0), 3);
        assert_eq!((page(24), page(1), page(0)), (23, 1, 1));
    }
}
