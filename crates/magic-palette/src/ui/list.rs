//! Blitz view: list (50 pooled rows + visible window).
//!
//! Owner: T1.4 (docs/plans/palette-3-plan.md).

use blitz_dom::NodeId;
use cascivo_blitz::Dom;
use palette_core::model::{MAX_ROWS, Row};

use super::rows::{RowNodes, window};

pub struct ListNodes {
    pub root: NodeId,
    pool: Vec<RowNodes>,
    first: usize,
    shown: usize,
}

impl ListNodes {
    pub fn lookup(dom: &Dom) -> Option<Self> {
        let root = dom.query("#v-list")?;
        let ids = dom.query_all_in(root, ".row");
        let pool: Vec<RowNodes> = ids
            .into_iter()
            .filter_map(|n| RowNodes::lookup(dom, n))
            .collect();
        (pool.len() == MAX_ROWS).then_some(Self {
            root,
            pool,
            first: 0,
            shown: 0,
        })
    }

    /// Index range of `rows` currently shown.
    pub fn visible(&self) -> (usize, usize) {
        (self.first, self.first + self.shown)
    }

    pub fn set(&mut self, dom: &mut Dom, rows: &[Row], selected: Option<usize>) {
        let rows = &rows[..rows.len().min(MAX_ROWS)];
        let (first, last) = window(rows, selected, self.first);
        // Pool slot i shows rows[first + i]; slots past the window are hidden.
        for (i, slot) in self.pool.iter_mut().enumerate() {
            let idx = first + i;
            if idx < last {
                slot.set(dom, &rows[idx], selected == Some(idx));
            } else if i < self.shown.max(last - first) {
                slot.hide(dom);
            }
        }
        self.first = first;
        self.shown = last - first;
    }
}
