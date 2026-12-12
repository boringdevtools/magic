//! Engine: 50-row window over at most 500 items. The selection wraps over all items; the window
//! scrolls the least needed to keep it visible (REF `scrollIntoView({block:'nearest'})`).

use crate::model::MAX_ROWS;

/// Items a mode may list in total (plan section 3: ≤ 500 per id).
pub const MAX_ITEMS: usize = 500;

/// First visible index after moving the selection to `selected`, given the previous `offset`.
pub fn scroll(offset: usize, selected: usize, total: usize, rows: usize) -> usize {
    if total <= rows {
        return 0;
    }
    let max = total - rows;
    let off = if selected < offset {
        selected
    } else if selected >= offset + rows {
        selected + 1 - rows
    } else {
        offset
    };
    off.min(max)
}

/// Move the selection by `delta`, wrapping (REF Up/Down).
pub fn step(selected: usize, delta: isize, total: usize) -> usize {
    if total == 0 {
        return 0;
    }
    let t = total as isize;
    ((selected as isize + delta) % t + t) as usize % total
}

/// Page moves clamp instead of wrapping.
pub fn page(selected: usize, delta: isize, total: usize) -> usize {
    if total == 0 {
        return 0;
    }
    (selected as isize + delta).clamp(0, total as isize - 1) as usize
}

/// Default window height.
pub const ROWS: usize = MAX_ROWS;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_window_scroll() {
        // (offset, selected, total) → offset
        let cases = [
            (0, 0, 10, 0),
            (0, 9, 10, 0),
            (0, 49, 500, 0),
            (0, 50, 500, 1),
            (1, 0, 500, 0),
            (0, 499, 500, 450),
            (450, 0, 500, 0),
            (100, 120, 500, 100),
            (480, 10, 60, 10),
        ];
        for (off, sel, total, want) in cases {
            assert_eq!(scroll(off, sel, total, ROWS), want, "{off} {sel} {total}");
        }
    }

    #[test]
    fn engine_window_step_wraps() {
        assert_eq!(step(0, -1, 5), 4);
        assert_eq!(step(4, 1, 5), 0);
        assert_eq!(step(2, 1, 5), 3);
        assert_eq!(step(0, 1, 0), 0);
        assert_eq!(page(3, 50, 10), 9);
        assert_eq!(page(3, -50, 10), 0);
    }
}
